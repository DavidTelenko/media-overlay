#!/usr/bin/env bash
set -euo pipefail

ACTION="${1:-setup}"

GLOBAL_ACTIONS=(
  play-pause
  next
  previous
  seek-forward
  seek-backward
  volume-up
  volume-down
  next-source
  previous-source
  toggle-overlay
)

kwrite_rule() {
  local group="$1" key="$2" val="$3"
  kwriteconfig6 --file kwinrulesrc --group "$group" --key "$key" "$val"
}

reconfigure_kwin() {
  if command -v qdbus6 >/dev/null 2>&1; then
    qdbus6 org.kde.KWin /KWin reconfigure >/dev/null 2>&1 || true
  fi
}

read_kwin_rules() {
  kreadconfig6 --file kwinrulesrc --group General --key rules 2>/dev/null || true
}

write_kwin_rules() {
  local rules_csv="$1"
  local count=0
  if [[ -n "$rules_csv" ]]; then
    count="$(printf '%s\n' "$rules_csv" | awk -F',' '{print NF}')"
  fi
  kwrite_rule General rules "$rules_csv"
  kwrite_rule General count "$count"
  reconfigure_kwin
}

setup_kde() {
  if ! command -v kwriteconfig6 >/dev/null 2>&1 || ! command -v kreadconfig6 >/dev/null 2>&1; then
    echo "==> KDE tools (kwriteconfig6/kreadconfig6) not found; skipping KWin overlay rules." >&2
    return 0
  fi

  echo "==> Configuring KDE KWin Raycast-style overlay window rules..."
  local popup="media-overlay-popup"
  kwrite_rule "$popup" Description "Media Overlay Popup"
  kwrite_rule "$popup" wmclass "media-overlay"
  kwrite_rule "$popup" wmclassmatch "1"
  kwrite_rule "$popup" types "1"
  kwrite_rule "$popup" noborder "true"
  kwrite_rule "$popup" noborderrule "2"
  kwrite_rule "$popup" above "true"
  kwrite_rule "$popup" aboverule "2"
  kwrite_rule "$popup" placement "4"
  kwrite_rule "$popup" placementrule "2"
  kwrite_rule "$popup" screen "0"
  kwrite_rule "$popup" screenrule "2"
  kwrite_rule "$popup" fullscreen "false"
  kwrite_rule "$popup" fullscreenrule "2"
  kwrite_rule "$popup" maximizehoriz "false"
  kwrite_rule "$popup" maximizehorizrule "2"
  kwrite_rule "$popup" maximizevert "false"
  kwrite_rule "$popup" maximizevertrule "2"
  kwrite_rule "$popup" skiptaskbar "true"
  kwrite_rule "$popup" skiptaskbarrule "2"
  kwrite_rule "$popup" skippager "true"
  kwrite_rule "$popup" skippagerrule "2"
  kwrite_rule "$popup" skipswitcher "true"
  kwrite_rule "$popup" skipswitcherrule "2"

  local keeper="media-overlay-keeper"
  kwrite_rule "$keeper" Description "Media Overlay Pre-warmed Keeper"
  kwrite_rule "$keeper" wmclass "media-overlay-keeper"
  kwrite_rule "$keeper" wmclassmatch "1"
  kwrite_rule "$keeper" types "1"
  kwrite_rule "$keeper" minimized "true"
  kwrite_rule "$keeper" minimizedrule "2"
  kwrite_rule "$keeper" noborder "true"
  kwrite_rule "$keeper" noborderrule "2"
  kwrite_rule "$keeper" acceptfocus "false"
  kwrite_rule "$keeper" acceptfocusrule "2"
  kwrite_rule "$keeper" opacityactive "0"
  kwrite_rule "$keeper" opacityactiverule "2"
  kwrite_rule "$keeper" opacityinactive "0"
  kwrite_rule "$keeper" opacityinactiverule "2"
  kwrite_rule "$keeper" skiptaskbar "true"
  kwrite_rule "$keeper" skiptaskbarrule "2"
  kwrite_rule "$keeper" skippager "true"
  kwrite_rule "$keeper" skippagerrule "2"
  kwrite_rule "$keeper" skipswitcher "true"
  kwrite_rule "$keeper" skipswitcherrule "2"

  local current
  current="$(read_kwin_rules)"
  local -a rules=()
  if [[ -n "$current" ]]; then
    IFS=',' read -r -a raw_rules <<< "$current"
    for r in "${raw_rules[@]}"; do
      r="${r#"${r%%[![:space:]]*}"}"
      r="${r%"${r##*[![:space:]]}"}"
      if [[ -n "$r" ]]; then
        rules+=("$r")
      fi
    done
  fi

  local id existing found
  for id in "$popup" "$keeper"; do
    found=0
    for existing in "${rules[@]+"${rules[@]}"}"; do
      if [[ "$existing" == "$id" ]]; then
        found=1
        break
      fi
    done
    if [[ "$found" -eq 0 ]]; then
      rules+=("$id")
    fi
  done

  local joined=""
  if [[ "${#rules[@]}" -gt 0 ]]; then
    joined="$(IFS=','; echo "${rules[*]}")"
  fi
  write_kwin_rules "$joined"
}

uninstall_kde() {
  if command -v qdbus6 >/dev/null 2>&1; then
    for action in "${GLOBAL_ACTIONS[@]}"; do
      qdbus6 org.kde.kglobalaccel /kglobalaccel org.kde.KGlobalAccel.unregister media-overlay "$action" >/dev/null 2>&1 || true
    done
  fi

  if ! command -v kwriteconfig6 >/dev/null 2>&1; then
    return 0
  fi

  echo "==> Removing KDE KWin overlay window rules..."
  local popup="media-overlay-popup"
  local keeper="media-overlay-keeper"
  kwriteconfig6 --file kwinrulesrc --group "$popup" --delete 2>/dev/null || true
  kwriteconfig6 --file kwinrulesrc --group "$keeper" --delete 2>/dev/null || true

  local rc_path="${XDG_CONFIG_HOME:-$HOME/.config}/kwinrulesrc"
  if [[ -f "$rc_path" ]]; then
    local tmp
    tmp="$(mktemp)"
    awk '
      /^\[.*\]$/ {
        skip = ($0 == "[media-overlay-popup]" || $0 == "[media-overlay-keeper]")
      }
      !skip { print }
    ' "$rc_path" > "$tmp"
    mv "$tmp" "$rc_path"
  fi

  if command -v kreadconfig6 >/dev/null 2>&1; then
    local current new_rules
    current="$(read_kwin_rules)"
    new_rules="$(printf '%s\n' "$current" | tr ',' '\n' | sed 's/^[[:space:]]*//;s/[[:space:]]*$//' | grep -vxE '(^$|media-overlay-popup|media-overlay-keeper)' | paste -sd ',' - || true)"
    write_kwin_rules "$new_rules"
  fi
}

case "$ACTION" in
  setup)
    setup_kde
    ;;
  uninstall)
    uninstall_kde
    ;;
  *)
    echo "Usage: $0 {setup|uninstall}" >&2
    exit 2
    ;;
esac
