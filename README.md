# LanDrop

Minimalistyczna, lekka aplikacja w języku Rust do bezpośredniego przesyłania plików w sieci lokalnej (LAN, peer-to-peer — bez chmury i bez centralnego serwera).

- **macOS (Apple Silicon / Mac mini M4):** natywna ikona na górnym pasku menu (`tray-icon` + `muda`, bez ikony w Docku).
- **Linux (CachyOS / KDE Plasma):** natywna ikona w dolnym zasobniku systemowym (`ksni` / StatusNotifierItem po DBusie, **bez zależności GTK**).
- **Automatyczne wykrywanie (mDNS):** usługa `_landrop._tcp.local.` przez `mdns-sd`.
- **Strumieniowanie plików:** wysyłanie (`reqwest` + `rustls`) i odbieranie (`axum`) prosto z/na dysk bez ładowania całych plików do RAM-u, bez nadpisywania istniejących plików (`zdjecie_1.jpg`, `zdjecie_2.jpg`, …).

---

## Szybka instalacja (gotowa binarka z GitHub Releases)

Jedna komenda dla **CachyOS Linux (x86_64)** oraz **macOS Apple Silicon (ARM64)** – pobiera najnowszą binarkę, tworzy `~/.config/landrop/config.toml` i konfiguruje autostart w tle (`systemd --user` / `launchd`):

```bash
curl -fsSL https://raw.githubusercontent.com/Goperek/drop/main/install.sh | bash
```

---

## Kompilacja i instalacja ze źródeł

Wymagany aktualny toolchain Rust (`rustup` / `cargo`).

```bash
# Budowanie binarki release
cargo build --release

# Instalacja do ~/.cargo/bin/landrop
cargo install --path .
```

Na Linuksie (CachyOS / KDE Plasma) aplikacja korzysta z czysto rustowego DBus (`ksni`, `notify-rust`, `rfd` z `xdg-desktop-portal`), więc **nie wymaga GTK ani OpenSSL**. Do natywnego okna wyboru plików w KDE wystarczy zainstalowany `xdg-desktop-portal-kde` (domyślnie obecny w KDE Plasma).

---

## Konfiguracja

Plik konfiguracyjny znajduje się w tej samej ścieżce na obu systemach:

```text
~/.config/landrop/config.toml
```

Przy pierwszym uruchomieniu plik zostanie utworzony automatycznie z domyślnymi wartościami. Możesz też skopiować gotowy przykład:

```bash
mkdir -p ~/.config/landrop

# Na Mac mini M4:
cp configs/config.macos.example.toml ~/.config/landrop/config.toml

# Na ThinkPad T14 (CachyOS / KDE Plasma):
cp configs/config.cachyos.example.toml ~/.config/landrop/config.toml
```

### Najważniejsze opcje
- `[device].name` – unikalna nazwa urządzenia widoczna w menu drugiego komputera.
- `[device].port` – port serwera HTTP (domyślnie `8765`).
- `[device].download_dir` – katalog zapisu pobranych plików (obsługuje `~`, tworzony automatycznie).
- `[device].auth_token` – opcjonalne wspólne hasło (`X-Auth-Token`); jeśli niepuste, oba urządzenia muszą mieć tę samą wartość.
- `[theme].icon_path` – opcjonalna ścieżka do własnej ikony `.svg` lub `.png` (puste = wbudowana ikona w kolorze `accent`).
- Zmiany w `config.toml` można wczytać bez restartu opcją **Przeładuj config** w menu zasobnika.

### Zapora sieciowa (Firewall)
Jeśli używasz firewalla (np. `ufw` na CachyOS lub macOS Firewall), zezwól na ruch w sieci lokalnej:
- **UDP `5353`** (mDNS – wykrywanie urządzeń),
- **TCP `8765`** (lub własny port z `config.toml` – przesyłanie plików).

```bash
# Przykład dla UFW (CachyOS):
sudo ufw allow 5353/udp
sudo ufw allow 8765/tcp
```

---

## Uruchamianie w tle (autostart)

### CachyOS / KDE Plasma (`systemd --user`)

Utwórz plik `~/.config/systemd/user/landrop.service`:

```ini
[Unit]
Description=LanDrop - lokalne przesyłanie plików w LAN
After=graphical-session.target network-online.target
PartOf=graphical-session.target

[Service]
ExecStart=%h/.cargo/bin/landrop
Restart=on-failure
RestartSec=3
Environment=RUST_LOG=landrop=info

[Install]
WantedBy=graphical-session.target
```

Włącz i uruchom usługę:

```bash
systemctl --user daemon-reload
systemctl --user enable --now landrop.service

# Podgląd logów:
journalctl --user -u landrop.service -f
```

### macOS (`launchd`)

Utwórz plik `~/Library/LaunchAgents/com.landrop.agent.plist` (podmień `TWOJ_USER` na swoją nazwę użytkownika macOS):

```xml
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN"
  "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>com.landrop.agent</string>
    <key>ProgramArguments</key>
    <array>
        <string>/Users/TWOJ_USER/.cargo/bin/landrop</string>
    </array>
    <key>RunAtLoad</key>
    <true/>
    <key>KeepAlive</key>
    <true/>
    <key>StandardOutPath</key>
    <string>/tmp/landrop.out.log</string>
    <key>StandardErrorPath</key>
    <string>/tmp/landrop.err.log</string>
</dict>
</plist>
```

Załaduj i uruchom usługę:

```bash
launchctl load -w ~/Library/LaunchAgents/com.landrop.agent.plist

# Zatrzymanie / wyładowanie:
launchctl unload -w ~/Library/LaunchAgents/com.landrop.agent.plist
```

---

## Aktualizacja

```bash
./update.sh
```

Skrypt wykonuje `git pull && cargo install --path . --force`. Po aktualizacji zrestartuj usługę:
- **CachyOS:** `systemctl --user restart landrop.service`
- **macOS:** `launchctl kickstart -k gui/$(id -u)/com.landrop.agent`

## Wydania (GitHub Releases)

Wypchnięcie taga w formacie `v*` (np. `git tag v0.1.0 && git push origin v0.1.0`) automatycznie uruchamia workflow `.github/workflows/release.yml`, który buduje binarki dla `macos-aarch64` i `linux-x86_64` oraz publikuje je w GitHub Releases.
