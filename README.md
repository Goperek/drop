# LanDrop

Minimalistyczna, lekka aplikacja w języku Rust do bezpośredniego przesyłania plików, całych folderów i schowka w sieci lokalnej (LAN, peer-to-peer — bez chmury i bez centralnego serwera).

- **macOS (Apple Silicon / Mac mini M4):** natywna ikona na górnym pasku menu (`tray-icon` + `muda`, bez ikony w Docku) + lekkie okno **Drop Zone**.
- **Linux (CachyOS / KDE Plasma):** natywna ikona w dolnym zasobniku systemowym (`ksni` / StatusNotifierItem po D-Busie, **bez zależności GTK**) + lekkie okno **Drop Zone** (Wayland & X11).
- **Drag & Drop na wybrane urządzenie:** pływające okno **Drop Zone** z przełącznikiem **📌 Przypnij (Zawsze na wierzchu)** — przeciągnij i upuść pliki lub całe foldery myszką prosto na kartę urządzenia albo na strefę upuszczania.
- **Przesyłanie całych folderów:** strumieniowe pakowanie i rozpakowywanie TAR w locie (bez plików tymczasowych, z ochroną przed path traversal).
- **Przesyłanie schowka (tekst i obrazy / screenshoty):** jednym kliknięciem lub skrótem klawiszowym — automatycznie trafia do schowka odbiorcy + powiadomienie.
- **Elastyczny zapis plików:** domyślnie zapisuje prosto w `~/Downloads` (bez osobnego podfolderu `LanDrop`), z możliwością zmiany katalogu z menu/okna oraz przełącznikiem **„Pytaj gdzie zapisać po odebraniu”**.
- **Konfigurowalne skróty klawiszowe:** globalne (macOS, Linux X11, KDE Plasma Wayland Portal + subkomendy CLI IPC) i lokalne w oknie Drop Zone, edytowalne z poziomu zakładki **Ustawienia** lub w `config.toml`.
- **Historia ostatnich transferów:** dostępna w podmenu zasobnika (**Ostatnie transfery**) i w oknie Drop Zone (kliknięcie otwiera plik/folder w Finderze/Dolphinie lub ponownie kopiuje schowek).

---

## Szybka instalacja (gotowa binarka z GitHub Releases)

Jedna komenda dla **CachyOS Linux (x86_64)** oraz **macOS Apple Silicon (ARM64)** – pobiera najnowszą binarkę, weryfikuje sumę SHA-256, instaluje do `~/.local/bin/landrop`, tworzy `~/.config/landrop/config.toml` i konfiguruje autostart w tle (`systemd --user` / `launchd`):

```bash
curl -fsSL https://raw.githubusercontent.com/Goperek/drop/main/install.sh | bash
```

---

## Kompilacja i instalacja ze źródeł

Wymagany aktualny toolchain Rust (`rustup` / `cargo`).

```bash
# Budowanie binarki release i instalacja do ~/.local/bin/landrop
cargo build --release
mkdir -p ~/.local/bin
install -m 755 target/release/landrop ~/.local/bin/landrop
```

Na Linuksie (CachyOS / KDE Plasma) aplikacja korzysta z czysto rustowego D-Bus (`ksni`, `notify-rust`, `rfd` z `xdg-desktop-portal`, `ashpd`) oraz `winit` (Wayland/X11), więc **nie wymaga GTK ani OpenSSL**. Do natywnego okna wyboru plików w KDE wystarczy `xdg-desktop-portal-kde` (domyślnie obecny w KDE Plasma).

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
- `[device].port` – port serwera HTTP (domyślnie `8765`; zmiana działa od razu po przeładowaniu configu bez restartu!).
- `[device].download_dir` – katalog zapisu pobranych plików (domyślnie `~/Downloads`, bez podfolderu `LanDrop`). Możesz go też zmienić z menu zasobnika lub w zakładce **Ustawienia**.
- `[device].ask_save_location` – `true` otwiera natywne okno wyboru miejsca zapisu po każdym odebranym pliku lub folderze.
- `[device].auto_clipboard` – `true` automatycznie kopiuje odebrany tekst lub obraz do schowka systemowego.
- `[device].auth_token` – opcjonalne wspólne hasło (`X-Auth-Token`); jeśli niepuste, oba urządzenia muszą mieć tę samą wartość.
- `[theme]` – kolorystyka, zaokrąglenia i rozmiar czcionki okna Drop Zone oraz opcjonalna własna ikona zasobnika (`icon_path`).
- `[shortcuts]` – własne globalne skróty klawiszowe (np. `CmdOrCtrl+Shift+D`, `CmdOrCtrl+Shift+V`, `CmdOrCtrl+Shift+F`), które można też wygodnie nagrywać w zakładce **Ustawienia** w oknie Drop Zone.

### Skróty klawiszowe i sterowanie CLI (IPC)
- **Globalne (domyślne, w pełni konfigurowalne):**
  - `Cmd+Shift+D` (macOS) / `Ctrl+Shift+D` (Linux) – otwórz / ukryj okno **Drop Zone**
  - `Cmd+Shift+V` / `Ctrl+Shift+V` – wyślij schowek do ostatniego/domyślnego urządzenia
  - `Cmd+Shift+F` / `Ctrl+Shift+F` – otwórz wybór plików (multi-select)
- **W oknie Drop Zone:**
  - `1`–`9` – szybki wybór urządzenia docelowego
  - `Cmd/Ctrl + V` – wyślij schowek do wybranego urządzenia
  - `Cmd/Ctrl + O` – wyślij pliki (`Cmd/Ctrl + Shift + O` – wyślij folder)
  - `Esc` – ukryj okno
- **Komendy CLI (np. do własnych skrótów KDE Plasma na Waylandzie):**
  ```bash
  landrop toggle           # otwiera / ukrywa okno Drop Zone
  landrop send-clipboard   # wysyła schowek do domyślnego urządzenia
  landrop send-files       # otwiera wybór plików do wysłania
  ```

### Zapora sieciowa (Firewall)
Zezwól na ruch w sieci lokalnej:
- **UDP `5353`** (mDNS – wykrywanie urządzeń),
- **TCP `8765`** (lub własny port z `config.toml` – przesyłanie plików, folderów i schowka).

```bash
# Przykład dla UFW (CachyOS):
sudo ufw allow 5353/udp
sudo ufw allow 8765/tcp
```

---

## Uruchamianie w tle (autostart)

### CachyOS / KDE Plasma (`systemd --user`)

Plik `~/.config/systemd/user/landrop.service`:

```ini
[Unit]
Description=LanDrop - lokalne przesyłanie plików w LAN
After=graphical-session.target network-online.target
PartOf=graphical-session.target

[Service]
ExecStart=%h/.local/bin/landrop
Restart=on-failure
RestartSec=3
Environment=RUST_LOG=landrop=info

[Install]
WantedBy=graphical-session.target
```

```bash
systemctl --user daemon-reload
systemctl --user enable --now landrop.service
journalctl --user -u landrop.service -f
```

### macOS (`launchd`)

Plik `~/Library/LaunchAgents/com.landrop.agent.plist` (podmień `TWOJ_USER`):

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
        <string>/Users/TWOJ_USER/.local/bin/landrop</string>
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

```bash
launchctl bootstrap gui/$(id -u) ~/Library/LaunchAgents/com.landrop.agent.plist
```

---

## Aktualizacja

```bash
./update.sh
```

Skrypt wykonuje `git pull`, buduje wersję release, instaluje binarkę w `~/.local/bin/landrop` i automatycznie restartuje usługę w tle.

## Wydania (GitHub Releases)

Wypchnięcie taga w formacie `v*` (np. `git tag v0.2.0 && git push origin v0.2.0`) automatycznie uruchamia workflow `.github/workflows/release.yml`, który buduje binarki dla `macos-aarch64` i `linux-x86_64` oraz publikuje je z sumami SHA-256 w GitHub Releases.
