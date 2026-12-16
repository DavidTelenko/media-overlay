#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

if command -v media-overlay >/dev/null 2>&1; then
  if media-overlay uninstall 2>/dev/null; then
    exit 0
  fi
fi

echo "==> Stopping and disabling media-overlay.service..."
systemctl --user disable --now media-overlay.service 2>/dev/null || true
rm -f "$HOME/.config/systemd/user/media-overlay.service"
systemctl --user daemon-reload 2>/dev/null || true

for env_script in "$SCRIPT_DIR"/env/*.sh; do
  if [[ -f "$env_script" ]]; then
    bash "$env_script" uninstall || true
  fi
done

RUNTIME_DIR="${XDG_RUNTIME_DIR:-/tmp}"
rm -f "$RUNTIME_DIR/media-overlay.sock" "$RUNTIME_DIR/media-overlay-ui.sock" "$RUNTIME_DIR/media-overlay-state.json"
rm -f "$HOME/.local/bin/media-overlay"

if command -v cargo >/dev/null 2>&1; then
  cargo uninstall media-overlay 2>/dev/null || true
fi

echo "==> media-overlay completely uninstalled."
