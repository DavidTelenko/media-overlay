#!/usr/bin/env bash
set -euo pipefail

REPO_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
BIN="$HOME/.cargo/bin/media-ctl"
UNIT="$HOME/.config/systemd/user/media-ctl.service"
LEGACY_UNIT="$HOME/.config/systemd/user/media-overlay.service"

# Linux builds enable both `overlay` and `volume` capabilities.
cargo install --locked --path "$REPO_DIR/crates/media-ctl" --profile fast-dev --features overlay,volume --force "$@"

if [[ -f "$LEGACY_UNIT" ]]; then
  systemctl --user disable --now media-overlay.service 2>/dev/null || true
  rm -f "$LEGACY_UNIT"
fi

if [[ -f "$UNIT" ]] && grep -qxF "ExecStart=$BIN daemon" "$UNIT"; then
  systemctl --user restart media-ctl.service
else
  "$BIN" setup
fi
