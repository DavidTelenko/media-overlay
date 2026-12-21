#!/usr/bin/env bash
set -euo pipefail

REPO_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
NO_DAEMON=0
CARGO_ARGS=()

for arg in "$@"; do
  if [[ "$arg" == "--no-daemon" ]]; then
    NO_DAEMON=1
  else
    CARGO_ARGS+=("$arg")
  fi
done

echo "==> Installing media-ctl (release, features: overlay,volume) via cargo..."
cargo install --locked --path "$REPO_DIR/crates/media-ctl" --features overlay,volume --force "${CARGO_ARGS[@]}"

if [[ "$NO_DAEMON" -eq 1 ]]; then
  echo "==> Running media-ctl setup --no-daemon..."
  "$HOME/.cargo/bin/media-ctl" setup --no-daemon
else
  echo "==> Running media-ctl setup (binary + systemd --user daemon)..."
  "$HOME/.cargo/bin/media-ctl" setup
fi
