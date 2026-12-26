#!/usr/bin/env bash
set -euo pipefail

REPO="Goperek/drop"
VERSION="${VERSION:-latest}"
INSTALL_DIR="${HOME}/.local/bin"
CONFIG_DIR="${HOME}/.config/landrop"
CONFIG_FILE="${CONFIG_DIR}/config.toml"

OS="$(uname -s)"
ARCH="$(uname -m)"

case "${OS}/${ARCH}" in
  Linux/x86_64)
    ASSET="landrop-linux-x86_64"
    EXAMPLE_CFG="configs/config.cachyos.example.toml"
    ;;
  Darwin/arm64|Darwin/aarch64)
    ASSET="landrop-macos-aarch64"
    EXAMPLE_CFG="configs/config.macos.example.toml"
    ;;
  *)
    echo "Nieobsługiwana platforma: ${OS}/${ARCH}" >&2
    echo "Obsługiwane: Linux x86_64 oraz macOS ARM64 (Apple Silicon)." >&2
    exit 1
    ;;
esac

ARCHIVE="${ASSET}.tar.gz"
if [ "${VERSION}" = "latest" ]; then
  DOWNLOAD_URL="https://github.com/${REPO}/releases/latest/download/${ARCHIVE}"
else
  DOWNLOAD_URL="https://github.com/${REPO}/releases/download/${VERSION}/${ARCHIVE}"
fi

TMP_DIR="$(mktemp -d)"
trap 'rm -rf "${TMP_DIR}"' EXIT

echo "==> Pobieranie ${ARCHIVE} (${VERSION})..."
if ! curl -fsSL "${DOWNLOAD_URL}" -o "${TMP_DIR}/${ARCHIVE}"; then
  if command -v gh >/dev/null 2>&1; then
    echo "==> Pobieranie przez curl nie powiodło się, próbuję przez GitHub CLI (gh)..."
    if [ "${VERSION}" = "latest" ]; then
      gh release download -R "${REPO}" -p "${ARCHIVE}" -D "${TMP_DIR}"
    else
      gh release download "${VERSION}" -R "${REPO}" -p "${ARCHIVE}" -D "${TMP_DIR}"
    fi
  else
    echo "Błąd: nie udało się pobrać ${DOWNLOAD_URL}." >&2
    echo "Sprawdź, czy release jest opublikowany (https://github.com/${REPO}/releases)." >&2
    echo "Jeśli repozytorium jest prywatne, zainstaluj i zaloguj 'gh' (gh auth login)." >&2
    exit 1
  fi
fi

echo "==> Rozpakowywanie i instalacja do ${INSTALL_DIR}/landrop..."
tar -xzf "${TMP_DIR}/${ARCHIVE}" -C "${TMP_DIR}"
mkdir -p "${INSTALL_DIR}" "${CONFIG_DIR}"
install -m 755 "${TMP_DIR}/landrop" "${INSTALL_DIR}/landrop"

if [ ! -f "${CONFIG_FILE}" ]; then
  if [ -f "${TMP_DIR}/${EXAMPLE_CFG}" ]; then
    cp "${TMP_DIR}/${EXAMPLE_CFG}" "${CONFIG_FILE}"
    echo "==> Utworzono domyślną konfigurację: ${CONFIG_FILE}"
  fi
else
  echo "==> Zachowano istniejącą konfigurację: ${CONFIG_FILE}"
fi

if [ "${OS}" = "Linux" ]; then
  SERVICE_DIR="${HOME}/.config/systemd/user"
  SERVICE_FILE="${SERVICE_DIR}/landrop.service"
  mkdir -p "${SERVICE_DIR}"

  cat << 'EOF' > "${SERVICE_FILE}"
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
EOF

  echo "==> Włączanie usługi systemd --user..."
  systemctl --user daemon-reload
  systemctl --user enable landrop.service
  systemctl --user restart landrop.service

  if command -v ufw >/dev/null 2>&1; then
    echo ""
    echo "UWAGA (firewall UFW): jeśli zapora jest włączona, odblokuj porty:"
    echo "  sudo ufw allow 5353/udp && sudo ufw allow 8765/tcp"
  fi
elif [ "${OS}" = "Darwin" ]; then
  AGENTS_DIR="${HOME}/Library/LaunchAgents"
  PLIST_FILE="${AGENTS_DIR}/com.landrop.agent.plist"
  mkdir -p "${AGENTS_DIR}"

  cat << EOF > "${PLIST_FILE}"
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN"
  "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>com.landrop.agent</string>
    <key>ProgramArguments</key>
    <array>
        <string>${INSTALL_DIR}/landrop</string>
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
EOF

  echo "==> Ładowanie usługi launchd..."
  launchctl unload "${PLIST_FILE}" >/dev/null 2>&1 || true
  launchctl load -w "${PLIST_FILE}"
fi

echo ""
echo "Gotowe! LanDrop został zainstalowany i uruchomiony w tle."
echo "Plik konfiguracyjny: ${CONFIG_FILE}"
