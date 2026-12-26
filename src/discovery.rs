use crate::config::Config;
use mdns_sd::{ServiceDaemon, ServiceEvent, ServiceInfo, instance_name_unescaped};
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::sync::broadcast;
use tracing::{debug, error, info, warn};

pub const SERVICE_TYPE: &str = "_landrop._tcp.local.";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Peer {
    pub fullname: String,
    pub name: String,
    pub ip: IpAddr,
    pub port: u16,
    pub version: Option<String>,
}

pub type PeerMap = Arc<RwLock<HashMap<String, Peer>>>;

pub fn sorted_peers(peers: &PeerMap) -> Vec<Peer> {
    let mut list: Vec<Peer> = peers
        .read()
        .map(|m| m.values().cloned().collect())
        .unwrap_or_default();
    list.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.ip.cmp(&b.ip))
    });
    list
}

pub struct DiscoveryHandle {
    daemon: ServiceDaemon,
    current_fullname: Arc<Mutex<Option<String>>>,
    self_id: String,
}

impl DiscoveryHandle {
    /// Uruchamia rozgłaszanie bieżącego urządzenia oraz nasłuchiwanie innych urządzeń w LAN przez mDNS.
    pub fn start(
        initial_config: &Config,
        peers: PeerMap,
        ui_tx: broadcast::Sender<()>,
    ) -> Result<Self, String> {
        let daemon =
            ServiceDaemon::new().map_err(|e| format!("Nie udało się uruchomić mDNS daemon: {e}"))?;

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let self_id = format!("{}-{:x}", std::process::id(), nanos);

        let current_fullname = Arc::new(Mutex::new(None));

        let handle = Self {
            daemon,
            current_fullname,
            self_id,
        };

        handle.register_service(initial_config)?;

        let receiver = handle
            .daemon
            .browse(SERVICE_TYPE)
            .map_err(|e| format!("Nie udało się rozpocząć przeglądania mDNS: {e}"))?;

        let self_id = handle.self_id.clone();
        let current_fullname = handle.current_fullname.clone();

        tokio::spawn(async move {
            info!("Nasłuchiwanie urządzeń mDNS ({SERVICE_TYPE})...");
            while let Ok(event) = receiver.recv_async().await {
                match event {
                    ServiceEvent::ServiceResolved(info) => {
                        if info.get_property_val_str("id") == Some(self_id.as_str()) {
                            debug!("Pominięto własną usługę mDNS (id={self_id})");
                            continue;
                        }
                        {
                            let own_fullname =
                                current_fullname.lock().ok().and_then(|g| g.clone());
                            if own_fullname.as_deref() == Some(info.get_fullname()) {
                                debug!(
                                    "Pominięto własną usługę mDNS (fullname={})",
                                    info.get_fullname()
                                );
                                continue;
                            }
                        }

                        let Some(ipv4) = select_best_ipv4(info.get_addresses_v4()) else {
                            debug!(
                                "Pominięto usługę {} – brak poprawnego adresu IPv4",
                                info.get_fullname()
                            );
                            continue;
                        };

                        let name = info
                            .get_property_val_str("name")
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(ToOwned::to_owned)
                            .unwrap_or_else(|| instance_name_unescaped(info.get_fullname()));

                        let version = info
                            .get_property_val_str("version")
                            .map(ToOwned::to_owned);

                        let peer = Peer {
                            fullname: info.get_fullname().to_string(),
                            name,
                            ip: IpAddr::V4(ipv4),
                            port: info.get_port(),
                            version,
                        };

                        let changed = peers
                            .write()
                            .map(|mut map| {
                                let prev = map.insert(peer.fullname.clone(), peer.clone());
                                prev.as_ref() != Some(&peer)
                            })
                            .unwrap_or(false);

                        if changed {
                            info!(
                                "Wykryto urządzenie: {} ({}:{})",
                                peer.name, peer.ip, peer.port
                            );
                            let _ = ui_tx.send(());
                        }
                    }
                    ServiceEvent::ServiceRemoved(_ty, fullname) => {
                        let removed = peers.write().ok().and_then(|mut map| map.remove(&fullname));
                        if let Some(peer) = removed {
                            info!("Urządzenie zniknęło z sieci: {} ({})", peer.name, peer.ip);
                            let _ = ui_tx.send(());
                        }
                    }
                    ServiceEvent::SearchStarted(_) | ServiceEvent::ServiceFound(_, _) => {}
                    ServiceEvent::SearchStopped(_) => {
                        debug!("Przeglądanie mDNS zatrzymane");
                        break;
                    }
                    _ => {}
                }
            }
        });

        Ok(handle)
    }

    /// Rejestruje lub aktualizuje rozgłaszanie bieżącego urządzenia w LAN.
    pub fn register_service(&self, config: &Config) -> Result<(), String> {
        let old_fullname = {
            let mut guard = self
                .current_fullname
                .lock()
                .map_err(|_| "Zatruty mutex current_fullname".to_string())?;
            guard.take()
        };

        if let Some(old) = old_fullname {
            if let Err(e) = self.daemon.unregister(&old) {
                warn!("Nie udało się wyrejestrować poprzedniej usługi mDNS ({old}): {e}");
            } else {
                debug!("Wyrejestrowano poprzednią usługę mDNS: {old}");
            }
        }

        let instance_name = sanitize_instance_name(&config.device.name);
        // Unikalny sufiks zapobiega kolizji z systemowym hostname `.local.` w mDNSResponder/Avahi.
        let host_name = format!("{}-landrop.local.", sanitize_host_label(&config.device.name));

        let local_ipv4 = detect_local_ipv4();
        let ip_str = local_ipv4.map(|ip| ip.to_string()).unwrap_or_default();

        let mut properties = HashMap::new();
        properties.insert("id".to_string(), self.self_id.clone());
        properties.insert("name".to_string(), config.device.name.clone());
        properties.insert("version".to_string(), env!("CARGO_PKG_VERSION").to_string());

        let service_info = ServiceInfo::new(
            SERVICE_TYPE,
            &instance_name,
            &host_name,
            ip_str.as_str(),
            config.device.port,
            properties,
        )
        .map_err(|e| format!("Błąd tworzenia ServiceInfo mDNS: {e}"))?
        .enable_addr_auto();

        let fullname = service_info.get_fullname().to_string();
        self.daemon
            .register(service_info)
            .map_err(|e| format!("Błąd rejestracji usługi mDNS: {e}"))?;

        if let Ok(mut guard) = self.current_fullname.lock() {
            *guard = Some(fullname);
        }

        info!(
            "Rozgłaszanie mDNS aktywne: {} (port {}, IP: {})",
            config.device.name,
            config.device.port,
            if ip_str.is_empty() { "auto" } else { &ip_str }
        );
        Ok(())
    }

    /// Wyrejestrowuje usługę i czysto zamyka daemon mDNS (wysyła pakiety goodbye).
    pub fn shutdown(&self) {
        if let Ok(mut guard) = self.current_fullname.lock()
            && let Some(fullname) = guard.take()
        {
            match self.daemon.unregister(&fullname) {
                Ok(rx) => {
                    let _ = rx.recv_timeout(std::time::Duration::from_millis(500));
                }
                Err(e) => warn!("Błąd wyrejestrowania mDNS przy zamykaniu: {e}"),
            }
        }

        match self.daemon.shutdown() {
            Ok(rx) => {
                let _ = rx.recv_timeout(std::time::Duration::from_millis(500));
                info!("Zamknięto daemon mDNS");
            }
            Err(e) => error!("Błąd zamykania daemona mDNS: {e}"),
        }
    }
}

fn is_virtual_interface(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    [
        "docker",
        "br-",
        "veth",
        "virbr",
        "utun",
        "tun",
        "tap",
        "tailscale",
        "wg",
        "vmnet",
        "vboxnet",
        "podman",
        "lo",
    ]
    .iter()
    .any(|prefix| lower.starts_with(prefix))
}

fn detect_local_ipv4() -> Option<Ipv4Addr> {
    if let Ok(ifaces) = local_ip_address::list_afinet_netifas() {
        let physical_v4: Vec<Ipv4Addr> = ifaces
            .iter()
            .filter(|(name, _)| !is_virtual_interface(name))
            .filter_map(|(_, ip)| match ip {
                IpAddr::V4(v4) => Some(*v4),
                IpAddr::V6(_) => None,
            })
            .collect();
        if let Some(best) = select_best_ipv4(physical_v4) {
            return Some(best);
        }

        let all_v4 = ifaces.into_iter().filter_map(|(_, ip)| match ip {
            IpAddr::V4(v4) => Some(v4),
            IpAddr::V6(_) => None,
        });
        if let Some(best) = select_best_ipv4(all_v4) {
            return Some(best);
        }
    }

    if let Ok(IpAddr::V4(v4)) = local_ip_address::local_ip()
        && !v4.is_loopback()
        && !v4.is_link_local()
    {
        return Some(v4);
    }

    None
}

fn select_best_ipv4<I: IntoIterator<Item = Ipv4Addr>>(ips: I) -> Option<Ipv4Addr> {
    let mut best_private: Option<Ipv4Addr> = None;
    let mut other_non_link: Option<Ipv4Addr> = None;
    let mut link_local_fallback: Option<Ipv4Addr> = None;

    for ip in ips {
        if ip.is_loopback() || ip.is_unspecified() {
            continue;
        }
        if ip.is_link_local() {
            if link_local_fallback.is_none() {
                link_local_fallback = Some(ip);
            }
            continue;
        }
        let octets = ip.octets();
        // Preferuj typowe podsieci LAN 192.168.x.x i 10.x.x.x (wyżej niż np. 172.17.x.x Dockera)
        if octets[0] == 192 && octets[1] == 168 {
            return Some(ip);
        }
        if ip.is_private() && best_private.is_none() {
            best_private = Some(ip);
        } else if other_non_link.is_none() {
            other_non_link = Some(ip);
        }
    }

    best_private.or(other_non_link).or(link_local_fallback)
}

fn sanitize_instance_name(name: &str) -> String {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        "LanDrop".to_string()
    } else {
        trimmed.chars().take(63).collect()
    }
}

fn sanitize_host_label(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches('-');
    if trimmed.is_empty() {
        "landrop".to_string()
    } else {
        trimmed.chars().take(50).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selects_non_loopback_non_link_local_ipv4() {
        let ips = vec![
            Ipv4Addr::new(127, 0, 0, 1),
            Ipv4Addr::new(169, 254, 10, 5),
            Ipv4Addr::new(172, 17, 0, 1),
            Ipv4Addr::new(192, 168, 1, 42),
        ];
        assert_eq!(select_best_ipv4(ips), Some(Ipv4Addr::new(192, 168, 1, 42)));
    }

    #[test]
    fn detects_virtual_interfaces() {
        assert!(is_virtual_interface("docker0"));
        assert!(is_virtual_interface("utun3"));
        assert!(is_virtual_interface("tailscale0"));
        assert!(!is_virtual_interface("en0"));
        assert!(!is_virtual_interface("wlan0"));
    }

    #[test]
    fn sanitizes_host_label() {
        assert_eq!(sanitize_host_label("Mac mini M4"), "mac-mini-m4");
        assert_eq!(sanitize_host_label("ThinkPad-T14"), "thinkpad-t14");
        assert_eq!(sanitize_host_label("!!!"), "landrop");
    }
}
