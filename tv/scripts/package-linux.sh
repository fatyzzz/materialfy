#!/bin/sh
# Builds dist/materialfy-tv_<version>_linux-<arch>.tar.gz for mini PCs, Raspberries and TV boxes running Linux.
# Usage: package-linux.sh x86_64|arm64|armhf. Build on Debian 12: its glibc becomes the oldest one the program accepts.
set -eu
cd "$(dirname "$0")/.."
case ${1:?give the architecture: x86_64, arm64 or armhf} in
    x86_64) rust=x86_64-unknown-linux-gnu gcc=x86_64-linux-gnu ;;
    arm64) rust=aarch64-unknown-linux-gnu gcc=aarch64-linux-gnu ;;
    armhf)
        rust=armv7-unknown-linux-gnueabihf gcc=arm-linux-gnueabihf
        export CXXFLAGS_armv7_unknown_linux_gnueabihf="-mfpu=neon"
        ;;
    *) echo "unknown architecture: $1" >&2; exit 1 ;;
esac
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)
target_id=$(echo "$rust" | tr - _)
env "CARGO_TARGET_$(echo "$target_id" | tr a-z A-Z)_LINKER=$gcc-gcc" "CC_$target_id=$gcc-gcc" "CXX_$target_id=$gcc-g++" \
    PKG_CONFIG_ALLOW_CROSS=1 "PKG_CONFIG_PATH_$target_id=/usr/lib/$gcc/pkgconfig" cargo build --locked --release --target "$rust"

name=materialfy-tv_${version}_linux-$1
folder=$(mktemp -d)
trap 'rm -rf "$folder"' EXIT
mkdir -p "$folder/$name" dist
cp "${CARGO_TARGET_DIR:-target}/$rust/release/materialfy-tv" linux/install.sh linux/materialfy-tv.desktop "$folder/$name/"
cp webos/largeIcon.png "$folder/$name/materialfy-tv.png"
tar --owner=0 --group=0 -czf "dist/$name.tar.gz" -C "$folder" "$name"
echo "dist/$name.tar.gz"
