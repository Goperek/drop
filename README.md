# LanDrop

Minimalistyczna, ultralekka aplikacja w języku Rust działająca wyłącznie w zasobniku systemowym (rozwijane menu, bez osobnych okien) do bezpośredniego przesyłania plików, całych folderów i schowka w sieci lokalnej (LAN, peer-to-peer — bez chmury i bez centralnego serwera).

- **macOS (Apple Silicon / Mac mini M4):** natywne rozwijane menu na górnym pasku menu (`tray-icon` + `muda` + `tao`, bez ikony w Docku).
- **Linux (CachyOS / KDE Plasma):** natywne rozwijane menu w dolnym zasobniku systemowym (`ksni` / StatusNotifierItem po D-Busie, **bez zależności GTK**).
- **Wysyłanie wielu plików i całych folderów:** strumieniowe przesyłanie prosto z/na dysk (foldery pakowane i rozpakowywane jako TAR w locie, bez plików tymczasowych i z ochroną przed path traversal).
- **Przesyłanie schowka (tekst i obrazy / screenshoty):** jednym kliknięciem z menu lub skrótem klawiszowym — automatycznie trafia do schowka odbiorcy + powiadomienie.
- **Elastyczny zapis plików:** domyślnie zapisuje prosto w `~/Downloads` (bez osobnego podfolderu `LanDrop`), z opcjami w menu **„Zmień folder zapisu...”** oraz **„Pytaj gdzie zapisać po odebraniu”**.
- **Konfigurowalne skróty klawiszowe:** globalne (macOS, Linux X11, KDE Plasma Wayland Portal + subkomendy CLI IPC), edytowalne w `config.toml` (skrót w menu **Edytuj config** + **Przeładuj config**).
- **Historia ostatnich transferów:** podmenu **Ostatnie transfery** w zasobniku (kliknięcie otwiera plik/folder w Finderze/Dolphinie lub ponownie kopiuje schowek).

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
cargo build --release
mkdir -p ~/.local/bin
install -m 755 target/release/landrop ~/.local/bin/landrop
```

Na Linuksie (CachyOS / KDE Plasma) aplikacja korzysta z czysto rustowego D-Bus (`ksni`, `notify-rust`, `rfd` z `xdg-desktop-portal`, `ashpd`), więc **nie wymaga GTK ani OpenSSL**.

---

## Konfiguracja

Plik konfiguracyjny znajduje się w tej samej ścieżce na obu systemach (możesz go otworzyć z menu opcją **Edytuj config**):

```text
~/.config/landrop/config.toml
```

### Najważniejsze opcje
- `[device].name` – unikalna nazwa urządzenia widoczna w menu drugiego komputera.
- `[device].port` – port serwera HTTP (domyślnie `8765`; zmiana działa od razu po **Przeładuj config** bez restartu).
- `[device].download_dir` – katalog zapisu (domyślnie `~/Downloads`, bez podfolderu `LanDrop`). Możesz go zmienić z menu opcją **Zmień folder zapisu...**.
- `[device].ask_save_location` – `true` otwiera okno wyboru miejsca zapisu po każdym odebranym pliku lub folderze.
- `[device].auto_clipboard` – `true` automatycznie kopiuje odebrany tekst lub obraz do schowka systemowego.
- `[device].auth_token` – opcjonalne wspólne hasło (`X-Auth-Token`).
- `[theme].icon_path` / `[theme].accent` – opcjonalna własna ikona SVG/PNG lub kolor domyślnej ikony.
- `[shortcuts]` – własne globalne skróty klawiszowe (wczytywane od razu przez **Przeładuj config**).

### Skróty klawiszowe i sterowanie CLI (IPC)
- **Globalne (domyślne, konfigurowalne w `[shortcuts]`):**
  - `Cmd+Shift+F` (macOS) / `Ctrl+Shift+F` (Linux) – wyślij pliki do ostatniego/domyślnego urządzenia
  - `Cmd+Shift+D` / `Ctrl+Shift+D` – wyślij cały folder
  - `Cmd+Shift+V` / `Ctrl+Shift+V` – wyślij schowek (tekst lub obraz)
- **Komendy CLI (np. do własnych skrótów KDE Plasma):**
  ```bash
  landrop send-files       # otwiera wybór plików do wysłania
  landrop send-folder      # otwiera wybór folderu do wysłania
  landrop send-clipboard   # wysyła schowek do domyślnego urządzenia
  ```

### Zapora sieciowa (Firewall)
Zezwól na ruch w sieci lokalnej:
- **UDP `5353`** (mDNS – wykrywanie urządzeń),
- **TCP `8765`** (lub własny port z `config.toml` – przesyłanie plików, folderów i schowka).

```bash
# CachyOS (UFW):
sudo ufw allow 5353/udp
sudo ufw allow 8765/tcp
```

---

## Aktualizacja

```bash
./update.sh
```

lub pobierając najnowszą gotową binarkę z GitHub Releases:

```bash
curl -fsSL https://raw.githubusercontent.com/Goperek/drop/main/install.sh | bash
```
