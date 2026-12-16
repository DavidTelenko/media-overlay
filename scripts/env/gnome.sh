#!/usr/bin/env bash
set -euo pipefail

ACTION="${1:-setup}"

SCHEMA="org.gnome.settings-daemon.plugins.media-keys"
CUSTOM_SCHEMA="org.gnome.settings-daemon.plugins.media-keys.custom-keybinding"
PATH_PREFIX="/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/media-overlay-"

has_gnome_schema() {
  command -v gsettings >/dev/null 2>&1 && gsettings list-keys "$SCHEMA" >/dev/null 2>&1
}

setup_gnome() {
  if ! has_gnome_schema; then
    echo "==> GNOME gsettings schema ($SCHEMA) not found; global shortcuts may not register." >&2
    return 0
  fi

  echo "==> GNOME desktop environment ready (global shortcuts will be synced via gsettings by the daemon)."
}

uninstall_gnome() {
  if ! has_gnome_schema; then
    return 0
  fi

  local current
  current="$(gsettings get "$SCHEMA" custom-keybindings 2>/dev/null || echo '@as []')"

  local -a kept=()
  local -a removed=()
  local entry
  while IFS= read -r entry; do
    [[ -z "$entry" ]] && continue
    if [[ "$entry" == "${PATH_PREFIX}"* ]]; then
      removed+=("$entry")
    else
      kept+=("'$entry'")
    fi
  done < <(printf '%s\n' "$current" | grep -oE "'[^']+'" | tr -d "'" || true)

  if [[ "${#removed[@]}" -eq 0 ]]; then
    return 0
  fi

  echo "==> Removing GNOME custom keybindings..."
  if [[ "${#kept[@]}" -gt 0 ]]; then
    local joined
    joined="$(IFS=','; echo "${kept[*]}" | sed 's/,/, /g')"
    gsettings set "$SCHEMA" custom-keybindings "[$joined]" 2>/dev/null || true
  else
    gsettings set "$SCHEMA" custom-keybindings "@as []" 2>/dev/null || true
  fi

  local path key
  for path in "${removed[@]}"; do
    for key in name command binding; do
      gsettings reset "${CUSTOM_SCHEMA}:${path}" "$key" 2>/dev/null || true
    done
  done
}

case "$ACTION" in
  setup)
    setup_gnome
    ;;
  uninstall)
    uninstall_gnome
    ;;
  *)
    echo "Usage: $0 {setup|uninstall}" >&2
    exit 2
    ;;
esac
