# LanDrop

[![Release](https://img.shields.io/github/v/release/Goperek/drop?style=flat-square&color=blue)](https://github.com/Goperek/drop/releases/latest)
[![License: MIT](https://img.shields.io/badge/license-MIT-green?style=flat-square)](LICENSE)
[![Rust](https://img.shields.io/badge/rust-2024%20edition-orange?style=flat-square)](https://www.rust-lang.org/)

**LanDrop** is a minimalist, ultra-lightweight peer-to-peer LAN transfer utility written in Rust. It lives unobtrusively in your system tray / menu bar with zero background bloat, no cloud relay, and no separate desktop windows—allowing instant transfers of files, entire folders, and clipboard content (text and images) across macOS and Linux.

---

## Features

- **Minimalist Native Menu Bar & System Tray**
  - **macOS (Apple Silicon):** native menu bar dropdown (`tray-icon` + `muda` + `tao`, accessory mode without a Dock icon) with a monochrome template glyph that adapts automatically to light/dark menu bars.
  - **Linux (KDE Plasma / Wayland & X11):** native `StatusNotifierItem` over D-Bus (`ksni`) with **zero GTK or OpenSSL dependencies**.
- **Zero-Configuration LAN Discovery:** automatic peer discovery and announcement over mDNS (`_landrop._tcp.local.`) with smart physical-interface selection (skips Docker/VPN virtual interfaces).
- **Direct Disk-to-Disk Streaming:**
  - Multi-file uploads (`POST /upload`) streamed directly from/to disk without loading files into RAM and without overwriting existing files (`photo.jpg` → `photo_1.jpg`).
  - Whole-folder transfers (`POST /upload-folder`) streamed on the fly as TAR archives with no temporary archive files and strict path-traversal / TarSlip protection.
- **Clipboard Sharing (Text & Images):** send text or screenshots (`POST /clipboard`) directly to another machine's clipboard with instant desktop notifications.
- **Flexible Save Behavior:** saves straight into `~/Downloads` by default (no extra nested subfolder), with one-click folder selection and an optional **"Ask where to save"** prompt on incoming transfers.
- **Customizable Global Shortcuts & CLI IPC:** configure global hotkeys in `config.toml` (macOS, Linux X11, KDE Plasma Wayland via XDG GlobalShortcuts Portal) or bind CLI commands (`landrop send-files`, `landrop send-folder`, `landrop send-clipboard`).
- **Transfer History:** quick submenu of recent transfers—click any file/folder to reveal it in Finder/Dolphin or any clipboard item to copy it again.
- **Built-in Multi-Language UI:** switch live between **Auto (System)** and 11 languages (**English, Polski, Deutsch, Español, Français, Italiano, Português, Українська, 中文 (简体), 日本語, 한국어**) directly from **Settings → Language**.
- **Built-in Auto-Updates & Autostart:** automatically checks GitHub Releases, verifies SHA-256 checksums, atomically swaps the binary, and seamlessly relaunches in place (`exec`). Launch-at-login can be toggled directly from the **Settings** submenu.

---

## Quick Install

Install the latest prebuilt binary for **macOS (Apple Silicon / ARM64)** or **Linux (x86_64)**, verify its SHA-256 checksum, create `~/.config/landrop/config.toml`, and configure background autostart (`launchd` / `systemd --user`):

```bash
curl -fsSL https://raw.githubusercontent.com/Goperek/drop/main/install.sh | bash
```

Once installed, LanDrop automatically keeps itself up to date whenever a new GitHub Release is published.

---

## Build from Source

Requires a recent Rust toolchain (`rustup` / `cargo`):

```bash
git clone https://github.com/Goperek/drop.git
cd drop
cargo build --release
mkdir -p ~/.local/bin
install -m 755 target/release/landrop ~/.local/bin/landrop
```

On Linux (e.g., CachyOS / Arch / KDE Plasma / Ubuntu / Fedora), LanDrop relies exclusively on pure-Rust D-Bus crates (`ksni`, `notify-rust`, `rfd` with `xdg-portal`, `ashpd`) and `rustls`, so **no GTK or OpenSSL development libraries are required**. Ensure `xdg-desktop-portal` (with your desktop backend such as `xdg-desktop-portal-kde` or `xdg-desktop-portal-gtk`) is installed for native file dialogs. On GNOME, install the *AppIndicator and KStatusNotifierItem Support* extension to display the system tray icon. Prebuilt releases target `macos-aarch64` and `linux-x86_64`; Intel Macs and Linux ARM64 machines can build directly from source using the commands above.

---

## Configuration

LanDrop uses a single configuration file on both macOS and Linux (accessible directly from **Settings → Edit config**):

```text
~/.config/landrop/config.toml
```

A default file is generated on first launch. Example configuration:

```toml
[device]
name = "Mac-mini-M4"           # unique peer name shown in the LAN menu
port = 8765                    # HTTP server port (reloads dynamically without restart)
download_dir = "~/Downloads"   # destination folder for incoming transfers
ask_save_location = false      # true = open save dialog on every incoming file/folder
auto_clipboard = true          # true = automatically copy received clipboard payload
auth_token = ""                # optional shared secret sent via X-Auth-Token header
notifications = true
language = "auto"              # "auto", "en", "pl", "de", "es", "fr", "it", "pt", "uk", "zh", "ja", "ko"

[theme]
icon_path = ""                 # optional custom SVG/PNG tray icon (empty = built-in white glyph)

[menu]
show_ip = false                # show peer IP addresses next to device names
show_open_folder = true
send_prefix = "auto"           # "auto" = localized prefix, "" = hide prefix, or custom text

[shortcuts]
enabled = true
send_files = "CmdOrCtrl+Shift+F"
send_folder = "CmdOrCtrl+Shift+D"
send_clipboard = "CmdOrCtrl+Shift+V"

[updates]
auto_update = true             # check GitHub Releases automatically and self-update
repo = "Goperek/drop"
check_interval_mins = 60
```

Changes to `config.toml` can be applied immediately without restarting via **Settings → Reload config** (including port changes, device name, and global hotkeys).

---

## Global Shortcuts & CLI IPC

| Action | Default macOS | Default Linux | CLI Command |
| :--- | :--- | :--- | :--- |
| Send files (multi-select) | `⌘⇧F` | `Ctrl+Shift+F` | `landrop send-files` |
| Send entire folder | `⌘⇧D` | `Ctrl+Shift+D` | `landrop send-folder` |
| Send clipboard (text/image) | `⌘⇧V` | `Ctrl+Shift+V` | `landrop send-clipboard` |

- Shortcuts target the most recently used peer (or the first discovered peer in your LAN).
- On **KDE Plasma Wayland**, global shortcuts are registered through the XDG `GlobalShortcuts` portal and can also be bound manually in System Settings using the CLI commands above (communicating with the running instance over a local Unix socket).

---

## Firewall Configuration

Allow local network traffic on the following ports:

- **UDP `5353`** — mDNS peer discovery
- **TCP `8765`** *(or your configured `[device].port`)* — HTTP transfers

```bash
# UFW (CachyOS / Arch / Ubuntu)
sudo ufw allow 5353/udp
sudo ufw allow 8765/tcp

# firewalld (Fedora / RHEL / openSUSE)
sudo firewall-cmd --add-port=5353/udp --add-port=8765/tcp --permanent
sudo firewall-cmd --reload
```

---

## Local HTTP Protocol

LanDrop exposes a minimal peer-to-peer HTTP API on `[device].port`:

| Endpoint | Method | Description |
| :--- | :--- | :--- |
| `/ping` | `GET` | Health check returning device name and version JSON |
| `/upload` | `POST` | Raw octet-stream (`X-File-Name`) or `multipart/form-data` file upload |
| `/upload-folder` | `POST` | Streaming `application/x-tar` folder upload (`X-Folder-Name`) |
| `/clipboard` | `POST` | Clipboard payload (`text/plain; charset=utf-8` or `image/png`) |

When `[device].auth_token` is set, all `POST` endpoints require a matching `X-Auth-Token` header verified in constant time. Traffic is plain HTTP intended for trusted local networks; setting `auth_token` is strongly recommended on shared LANs.

---

## Autostart & Auto-Updates

- **Autostart:** managed natively from **Settings → Launch at login** (creates/removes `~/Library/LaunchAgents/com.landrop.agent.plist` on macOS or `~/.config/systemd/user/landrop.service` on Linux).
- **Auto-Updates:** enabled by default (`[updates].auto_update = true`). LanDrop checks GitHub Releases 15 seconds after startup and periodically thereafter, verifies the `.sha256` checksum before unpacking, atomically replaces the running executable, and seamlessly relaunches in place (`exec`) while preserving the supervisor PID. You can also trigger a manual check anytime via **Settings → Check for updates**.

---

## Releasing New Versions

Pushing a semantic version tag (`v*`, e.g., `git tag v0.4.0 && git push origin v0.4.0`) triggers [`.github/workflows/release.yml`](.github/workflows/release.yml), which compiles release binaries for `macos-aarch64` and `linux-x86_64`, generates SHA-256 checksums, and publishes them to GitHub Releases. Running LanDrop instances will automatically detect and install the new version.

---

## License

MIT — see [LICENSE](LICENSE).
