#!/bin/bash
set -euo pipefail
export DEBIAN_FRONTEND=noninteractive
export ARCH=arm64
export CROSS_COMPILE=aarch64-linux-gnu-
export GIT_CONFIG_COUNT=1
export GIT_CONFIG_KEY_0=safe.directory
export GIT_CONFIG_VALUE_0=/src

log() { echo "=== $(date -Is) $* ==="; }

if ! command -v aarch64-linux-gnu-gcc >/dev/null 2>&1 || ! command -v dpkg-buildpackage >/dev/null 2>&1; then
  log "install toolchain"
  dpkg --add-architecture arm64
  apt-get update
  apt-get install -y git gcc-aarch64-linux-gnu bison flex libssl-dev libssl-dev:arm64 libelf-dev debhelper bc rsync kmod cpio
fi

jobs="$(nproc)"
log "cpus ${jobs}"

rm -rf /tmp/kbuild
mkdir -p /tmp/kbuild
log "clone onto ext4"
git clone --no-checkout /src /tmp/kbuild/linux
cd /tmp/kbuild/linux
git checkout --force 93a71ee9468dd8d47a9e082e5d818608f08712e3

log "configure"
make ufi003_defconfig
./scripts/config --enable CONFIG_RPMSG_CTRL
make olddefconfig
grep -E '^CONFIG_RPMSG(_CHAR|_CTRL)?=' .config

log "build"
export DPKG_FLAGS="-j${jobs}"
make deb-pkg -j"${jobs}"

log "collect"
mkdir -p /out
rm -f /out/*.deb /out/*.buildinfo /out/*.changes
cp -f /tmp/kbuild/*.deb /tmp/kbuild/*.buildinfo /tmp/kbuild/*.changes /out/ 2>/dev/null || cp -f /tmp/kbuild/*.deb /out/
ls -lh /out
log "done"
