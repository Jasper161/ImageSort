#!/bin/bash
set -euo pipefail

# Run inside the Bookworm Rust build container, from the checkout root.
output=$(realpath -m "${1:?output directory required}")
export DEBIAN_FRONTEND=noninteractive
apt-get update
apt-get install -y --no-install-recommends \
    build-essential pkg-config cmake nasm libwayland-dev libxkbcommon-dev dpkg-dev desktop-file-utils python3
cargo install --version 0.9.3 --locked --features cli cargo-about
cargo build --release --locked --manifest-path Source/Cargo.toml
bash scripts/package-linux-deb.sh "$output"

# The tests restore this fixture at the same path on each disposable target.
export IMAGESORT_LINUX_INSTALLER_FIXTURE=/tmp/imagesort-installer-fixture
cargo test --release --locked --manifest-path Source/Cargo.toml \
    import::tests::seed_linux_installer_state -- --exact --ignored
tar -C /tmp -cf "$output/fixture.tar" imagesort-installer-fixture
