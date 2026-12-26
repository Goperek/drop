#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")"

echo "Aktualizacja repozytorium LanDrop..."
git pull

echo "Budowanie i instalacja najnowszej wersji landrop..."
cargo install --path . --force

echo "Gotowe! Uruchom ponownie usługę LanDrop, aby korzystać z nowej wersji."
