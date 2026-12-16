#!/usr/bin/env bash
set -euo pipefail

APP_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
BIN_DIR="$HOME/.local/bin"
CONFIG_DIR="$HOME/.config/media-overlay"
SYSTEMD_USER_DIR="$HOME/.config/systemd/user"

mkdir -p "$BIN_DIR" "$SYSTEMD_USER_DIR"

echo "==> Building media-overlay (release)..."
cargo build --release --manifest-path "$APP_DIR/Cargo.toml"

echo "==> Installing binary to $BIN_DIR/media-overlay..."
install -m 755 "$APP_DIR/target/release/media-overlay" "$BIN_DIR/media-overlay"

if [[ ! -e "$CONFIG_DIR/config.toml" ]]; then
  echo "==> Creating default config at $CONFIG_DIR/config.toml..."
  mkdir -p "$CONFIG_DIR"
  cp "$APP_DIR/config.example.toml" "$CONFIG_DIR/config.toml"
fi

echo "==> Linking systemd user unit..."
ln -sf "$APP_DIR/media-overlay.service" "$SYSTEMD_USER_DIR/media-overlay.service"

if command -v kwriteconfig6 >/dev/null 2>&1; then
  echo "==> Ensuring KDE KWin Raycast-style overlay window rules..."
  RULE_ID="media-overlay-popup"
  kwriteconfig6 --file kwinrulesrc --group "$RULE_ID" --key Description "Media Overlay Popup"
  kwriteconfig6 --file kwinrulesrc --group "$RULE_ID" --key wmclass "media-overlay"
  kwriteconfig6 --file kwinrulesrc --group "$RULE_ID" --key wmclassmatch 1
  kwriteconfig6 --file kwinrulesrc --group "$RULE_ID" --key types 1
  kwriteconfig6 --file kwinrulesrc --group "$RULE_ID" --key noborder true
  kwriteconfig6 --file kwinrulesrc --group "$RULE_ID" --key noborderrule 2
  kwriteconfig6 --file kwinrulesrc --group "$RULE_ID" --key above true
  kwriteconfig6 --file kwinrulesrc --group "$RULE_ID" --key aboverule 2
  kwriteconfig6 --file kwinrulesrc --group "$RULE_ID" --key placement 4
  kwriteconfig6 --file kwinrulesrc --group "$RULE_ID" --key placementrule 2
  kwriteconfig6 --file kwinrulesrc --group "$RULE_ID" --key screen 0
  kwriteconfig6 --file kwinrulesrc --group "$RULE_ID" --key screenrule 2
  kwriteconfig6 --file kwinrulesrc --group "$RULE_ID" --key fullscreen false
  kwriteconfig6 --file kwinrulesrc --group "$RULE_ID" --key fullscreenrule 2
  kwriteconfig6 --file kwinrulesrc --group "$RULE_ID" --key maximizehoriz false
  kwriteconfig6 --file kwinrulesrc --group "$RULE_ID" --key maximizehorizrule 2
  kwriteconfig6 --file kwinrulesrc --group "$RULE_ID" --key maximizevert false
  kwriteconfig6 --file kwinrulesrc --group "$RULE_ID" --key maximizevertrule 2
  kwriteconfig6 --file kwinrulesrc --group "$RULE_ID" --key skiptaskbar true
  kwriteconfig6 --file kwinrulesrc --group "$RULE_ID" --key skiptaskbarrule 2
  kwriteconfig6 --file kwinrulesrc --group "$RULE_ID" --key skippager true
  kwriteconfig6 --file kwinrulesrc --group "$RULE_ID" --key skippagerrule 2
  kwriteconfig6 --file kwinrulesrc --group "$RULE_ID" --key skipswitcher true
  kwriteconfig6 --file kwinrulesrc --group "$RULE_ID" --key skipswitcherrule 2

  KEEPER_ID="media-overlay-keeper"
  kwriteconfig6 --file kwinrulesrc --group "$KEEPER_ID" --key Description "Media Overlay Pre-warmed Keeper"
  kwriteconfig6 --file kwinrulesrc --group "$KEEPER_ID" --key wmclass "media-overlay-keeper"
  kwriteconfig6 --file kwinrulesrc --group "$KEEPER_ID" --key wmclassmatch 1
  kwriteconfig6 --file kwinrulesrc --group "$KEEPER_ID" --key types 1
  kwriteconfig6 --file kwinrulesrc --group "$KEEPER_ID" --key minimized true
  kwriteconfig6 --file kwinrulesrc --group "$KEEPER_ID" --key minimizedrule 2
  kwriteconfig6 --file kwinrulesrc --group "$KEEPER_ID" --key noborder true
  kwriteconfig6 --file kwinrulesrc --group "$KEEPER_ID" --key noborderrule 2
  kwriteconfig6 --file kwinrulesrc --group "$KEEPER_ID" --key acceptfocus false
  kwriteconfig6 --file kwinrulesrc --group "$KEEPER_ID" --key acceptfocusrule 2
  kwriteconfig6 --file kwinrulesrc --group "$KEEPER_ID" --key opacityactive 0
  kwriteconfig6 --file kwinrulesrc --group "$KEEPER_ID" --key opacityactiverule 2
  kwriteconfig6 --file kwinrulesrc --group "$KEEPER_ID" --key opacityinactive 0
  kwriteconfig6 --file kwinrulesrc --group "$KEEPER_ID" --key opacityinactiverule 2
  kwriteconfig6 --file kwinrulesrc --group "$KEEPER_ID" --key skiptaskbar true
  kwriteconfig6 --file kwinrulesrc --group "$KEEPER_ID" --key skiptaskbarrule 2
  kwriteconfig6 --file kwinrulesrc --group "$KEEPER_ID" --key skippager true
  kwriteconfig6 --file kwinrulesrc --group "$KEEPER_ID" --key skippagerrule 2
  kwriteconfig6 --file kwinrulesrc --group "$KEEPER_ID" --key skipswitcher true
  kwriteconfig6 --file kwinrulesrc --group "$KEEPER_ID" --key skipswitcherrule 2

  CURRENT_RULES="$(kreadconfig6 --file kwinrulesrc --group General --key rules || true)"
  for ADD_ID in "$RULE_ID" "$KEEPER_ID"; do
    if [[ ",$CURRENT_RULES," != *",$ADD_ID,"* ]]; then
      if [[ -n "$CURRENT_RULES" ]]; then
        CURRENT_RULES="$CURRENT_RULES,$ADD_ID"
      else
        CURRENT_RULES="$ADD_ID"
      fi
    fi
  done

  COUNT="$(echo "$CURRENT_RULES" | awk -F',' '{print NF}')"
  kwriteconfig6 --file kwinrulesrc --group General --key rules "$CURRENT_RULES"
  kwriteconfig6 --file kwinrulesrc --group General --key count "$COUNT"

  if command -v qdbus6 >/dev/null 2>&1; then
    qdbus6 org.kde.KWin /KWin reconfigure >/dev/null 2>&1 || true
  fi
fi

echo "==> Reloading and enabling media-overlay.service..."
systemctl --user daemon-reload
systemctl --user enable --now media-overlay.service
systemctl --user restart media-overlay.service

echo "==> Done! Status:"
systemctl --user --no-pager status media-overlay.service || true
