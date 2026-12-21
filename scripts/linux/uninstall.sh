#!/usr/bin/env bash
set -euo pipefail

REPO_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"

if command -v media-ctl >/dev/null 2>&1; then
  if media-ctl uninstall 2>/dev/null; then
    exit 0
  fi
fi

echo "==> Stopping and disabling media-ctl.service..."
for unit in media-ctl.service media-overlay.service; do
  systemctl --user disable --now "$unit" 2>/dev/null || true
  rm -f "$HOME/.config/systemd/user/$unit"
done
systemctl --user daemon-reload 2>/dev/null || true

for env_script in "$REPO_DIR"/scripts/env/*.sh; do
  if [[ -f "$env_script" ]]; then
    bash "$env_script" uninstall || true
  fi
done

RUNTIME_DIR="${XDG_RUNTIME_DIR:-/tmp}"
rm -f "$RUNTIME_DIR/media-ctl.sock" "$RUNTIME_DIR/media-overlay.sock" "$RUNTIME_DIR/media-overlay-ui.sock" "$RUNTIME_DIR/media-overlay-state.json"
rm -f "$HOME/.local/bin/media-ctl" "$HOME/.local/bin/media-overlay"

if command -v cargo >/dev/null 2>&1; then
  cargo uninstall media-ctl 2>/dev/null || true
  cargo uninstall media-overlay 2>/dev/null || true
fi

echo "==> media-ctl completely uninstalled."
