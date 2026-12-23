# Cross-platform task runner for media-ctl
set windows-shell := ["powershell.exe", "-NoLogo", "-NoProfile", "-Command"]

default:
    @just --list

# Fast local development build & daemon reload
[unix]
dev *args:
    ./scripts/linux/dev.sh {{args}}

[windows]
dev *args:
    ./scripts/windows/dev.ps1 {{args}}

# Release install + user daemon / logon registration (pass --no-daemon / -NoDaemon to skip daemon)
[unix]
install *args:
    ./scripts/linux/install.sh {{args}}

[windows]
install *args:
    ./scripts/windows/install.ps1 {{args}}

# Stop daemon, remove startup registration, and delete installed binary
[unix]
uninstall:
    ./scripts/linux/uninstall.sh

[windows]
uninstall:
    ./scripts/windows/uninstall.ps1

# Run lint, test, and compile-time feature-matrix verification
[unix]
check:
    cargo check --workspace --no-default-features
    cargo check -p media-ctl --no-default-features --features overlay
    cargo check -p media-ctl --no-default-features --features volume
    cargo check -p media-ctl --all-features
    cargo clippy --workspace --all-targets --no-default-features -- -D warnings
    cargo clippy --workspace --all-targets --all-features -- -D warnings
    cargo test --workspace --no-default-features
    cargo test --workspace --all-features

[windows]
check:
    cargo check -p media-core --no-default-features
    cargo check -p media-win-smtc --no-default-features
    cargo check -p media-win-smtc --features volume
    cargo check -p media-gpui-overlay --no-default-features
    cargo check -p media-ctl --no-default-features
    cargo check -p media-ctl --no-default-features --features overlay
    cargo check -p media-ctl --no-default-features --features overlay,volume
    cargo clippy -p media-core -p media-win-smtc -p media-gpui-overlay -p media-ctl --all-targets --no-default-features --features overlay,volume -- -D warnings
    cargo test -p media-core -p media-win-smtc -p media-gpui-overlay -p media-ctl --no-default-features --features overlay,volume
