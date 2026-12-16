#!/usr/bin/env bash
set -euo pipefail

if command -v media-overlay >/dev/null 2>&1; then
  if media-overlay uninstall 2>/dev/null; then
    exit 0
  fi
fi

echo "==> Stopping and disabling media-overlay.service..."
systemctl --user disable --now media-overlay.service 2>/dev/null || true
rm -f "$HOME/.config/systemd/user/media-overlay.service"
systemctl --user daemon-reload 2>/dev/null || true

if command -v qdbus6 >/dev/null 2>&1; then
  for action in play-pause next previous seek-forward seek-backward volume-up volume-down toggle-overlay; do
    qdbus6 org.kde.kglobalaccel /kglobalaccel org.kde.KGlobalAccel.unregister media-overlay "$action" >/dev/null 2>&1 || true
  done
fi

if command -v kwriteconfig6 >/dev/null 2>&1; then
  CURRENT_RULES="$(kreadconfig6 --file kwinrulesrc --group General --key rules || true)"
  NEW_RULES="$(echo "$CURRENT_RULES" | tr ',' '\n' | grep -vxE 'media-overlay-popup|media-overlay-keeper' | paste -sd ',' - || true)"
  if [[ -n "$NEW_RULES" ]]; then
    COUNT="$(echo "$NEW_RULES" | awk -F',' '{print NF}')"
  else
    COUNT=0
  fi
  kwriteconfig6 --file kwinrulesrc --group General --key rules "$NEW_RULES"
  kwriteconfig6 --file kwinrulesrc --group General --key count "$COUNT"
  if command -v qdbus6 >/dev/null 2>&1; then
    qdbus6 org.kde.KWin /KWin reconfigure >/dev/null 2>&1 || true
  fi
fi

RUNTIME_DIR="${XDG_RUNTIME_DIR:-/tmp}"
rm -f "$RUNTIME_DIR/media-overlay.sock" "$RUNTIME_DIR/media-overlay-ui.sock" "$RUNTIME_DIR/media-overlay-state.json"
rm -f "$HOME/.local/bin/media-overlay"

if command -v cargo >/dev/null 2>&1; then
  cargo uninstall media-overlay 2>/dev/null || true
fi

echo "==> media-overlay completely uninstalled."
