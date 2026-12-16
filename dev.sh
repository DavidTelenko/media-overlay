#!/usr/bin/env bash
set -euo pipefail

APP_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
BIN="$HOME/.cargo/bin/media-overlay"
UNIT="$HOME/.config/systemd/user/media-overlay.service"

cargo install --locked --offline --path "$APP_DIR" --profile fast-dev --force "$@"

if [[ -f "$UNIT" ]] && grep -qxF "ExecStart=$BIN daemon" "$UNIT"; then
  systemctl --user restart media-overlay.service
else
  "$BIN" setup
fi
