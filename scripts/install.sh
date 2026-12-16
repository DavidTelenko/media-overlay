#!/usr/bin/env bash
set -euo pipefail

APP_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

echo "==> Installing media-overlay via cargo..."
cargo install --locked --path "$APP_DIR" --force

echo "==> Running media-overlay setup..."
"$HOME/.cargo/bin/media-overlay" setup
