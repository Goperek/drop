#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")"

INSTALL_DIR="${HOME}/.local/bin"
OS="$(uname -s)"

echo "==> Aktualizacja repozytorium LanDrop..."
git pull

echo "==> Budowanie najnowszej wersji release..."
cargo build --release

echo "==> Instalacja binarki do ${INSTALL_DIR}/landrop..."
mkdir -p "${INSTALL_DIR}"
install -m 755 "target/release/landrop" "${INSTALL_DIR}/landrop"

if [ "${OS}" = "Linux" ] && systemctl --user is-enabled landrop.service >/dev/null 2>&1; then
  echo "==> Restartowanie usługi systemd --user..."
  systemctl --user restart landrop.service
elif [ "${OS}" = "Darwin" ] && [ -f "${HOME}/Library/LaunchAgents/com.landrop.agent.plist" ]; then
  echo "==> Restartowanie usługi launchd..."
  launchctl kickstart -k "gui/$(id -u)/com.landrop.agent" >/dev/null 2>&1 || true
fi

echo "Gotowe! LanDrop został zaktualizowany (${INSTALL_DIR}/landrop)."
