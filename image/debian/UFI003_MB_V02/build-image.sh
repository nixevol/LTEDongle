#!/bin/bash
# 在 debian:trixie 容器里，把已编译的 linux-image 放进可刷写的 boot.img 和 rootfs.img。
# 不读取、不写入正在运行的板子。
set -euo pipefail
export DEBIAN_FRONTEND=noninteractive

VER=6.12.49-msm8916-g93a71ee9468d
DEB=/kernel/linux-image-${VER}_6.12.49-g93a71ee9468d-1_arm64.deb
PAGE=2048
CMDLINE="earlycon root=PARTUUID=a7ab80e8-e9d1-e8cd-f157-93f69b1d141e console=ttyMSM0,115200 no_framebuffer=true rw"

log() { echo "=== $(date -Is) $* ==="; }

log "tools"
apt-get update -qq
apt-get install -y -qq e2fsprogs zstd cpio python3 kmod qemu-user-static >/dev/null

mkdir -p /work /mnt/r /out
log "extract package"
rm -rf /work/deb
dpkg-deb -x "$DEB" /work/deb
dpkg-deb -e "$DEB" /work/deb-control
echo "---- preinst ----"
cat /work/deb-control/preinst
if grep -E 'dd |/dev/mmc|partlabel|flash-kernel' /work/deb-control/preinst /work/deb-control/postinst; then
  echo "maintainer script would write a disk" >&2
  exit 1
fi

VMLINUZ=/work/deb/boot/vmlinuz-${VER}
DTB=/work/deb/usr/lib/linux-image-${VER}/qcom/msm8916-thwc-ufi003.dtb
test -f "$VMLINUZ"
test -f "$DTB"
python3 - "$VMLINUZ" << 'PY'
import pathlib, sys
data = pathlib.Path(sys.argv[1]).read_bytes()[:4]
if data[:2] != b"\x1f\x8b":
    raise SystemExit(f"vmlinuz is not gzip: {data.hex()}")
print("vmlinuz gzip", data.hex())
PY
if ! grep -q '^CONFIG_RPMSG_CTRL=y' /work/deb/boot/config-${VER}; then
  echo "package config is missing CONFIG_RPMSG_CTRL=y" >&2
  exit 1
fi
grep -n rpmsg_ctrl /work/deb/lib/modules/${VER}/modules.builtin

log "unpack current ramdisk"
python3 - << 'PY'
import pathlib, struct
b = pathlib.Path("/src/boot.img").read_bytes()
kernel_size, _, ramdisk_size, *_rest = struct.unpack_from("<8I", b, 8)
page = 2048
kernel = b[page:page + kernel_size]
idx = kernel.find(bytes.fromhex("d00dfeed"))
if idx < 0:
    raise SystemExit("old boot kernel has no dtb")
pathlib.Path("/work/old-vmlinuz").write_bytes(kernel[:idx])
off = ((page + kernel_size + page - 1) // page) * page
pathlib.Path("/work/ramdisk.zst").write_bytes(b[off:off + ramdisk_size])
print("old vmlinuz", idx, "ramdisk", ramdisk_size)
PY
rm -rf /work/rd
mkdir -p /work/rd
zstd -d -c /work/ramdisk.zst | (cd /work/rd && cpio -id --quiet)
if ! cmp -s /work/old-vmlinuz "$VMLINUZ"; then
  echo "vmlinuz differs from the image currently shipped"
else
  echo "new vmlinuz is identical to the shipped boot image" >&2
  exit 1
fi

log "refresh initramfs modules"
find /work/rd/usr/lib/modules -type f | sed 's/.*\.//' | sort | uniq -c
python3 - << PY
import pathlib, shutil, sys
ver = "${VER}"
old_root = pathlib.Path("/work/rd/usr/lib/modules") / ver
new_root = pathlib.Path("/work/deb/lib/modules") / ver
if not old_root.is_dir():
    sys.exit(f"initramfs has no modules for {ver}")
replaced = 0
missing = []
for old in old_root.rglob("*"):
    if not old.is_file():
        continue
    name = old.name
    base = name
    for suffix in (".xz", ".zst", ".gz"):
        if name.endswith(".ko" + suffix):
            base = name[: -len(suffix)]
            break
    if not base.endswith(".ko") and not name.startswith("modules."):
        continue
    if name.startswith("modules."):
        source = new_root / name
        if source.is_file():
            shutil.copy2(source, old)
            replaced += 1
        continue
    rel = old.relative_to(old_root)
    candidates = [
        new_root / rel.parent / base,
        new_root / rel.parent / f"{base}.xz",
        new_root / rel.parent / f"{base}.gz",
        new_root / rel.parent / f"{base}.zst",
        new_root / rel,
    ]
    source = next((item for item in candidates if item.is_file()), None)
    if source is None:
        missing.append(str(rel))
        continue
    data = source.read_bytes()
    if source.name.endswith(".ko.xz"):
        import lzma
        data = lzma.decompress(data)
    elif source.name.endswith(".ko.gz"):
        import gzip
        data = gzip.decompress(data)
    elif source.name.endswith(".ko.zst"):
        import subprocess
        proc = subprocess.run(["zstd", "-d", "-c"], input=data, capture_output=True)
        if proc.returncode != 0:
            sys.exit(proc.stderr.decode())
        data = proc.stdout
    if name.endswith(".ko.xz"):
        import lzma
        data = lzma.compress(data)
    elif name.endswith(".ko.gz"):
        import gzip
        data = gzip.compress(data)
    elif name.endswith(".ko.zst"):
        import subprocess
        proc = subprocess.run(["zstd", "-19", "-c"], input=data, capture_output=True)
        if proc.returncode != 0:
            sys.exit(proc.stderr.decode())
        data = proc.stdout
    old.write_bytes(data)
    replaced += 1
print("replaced", replaced)
if missing:
    print("missing", len(missing))
    print("\n".join(missing[:30]))
    sys.exit(1)
PY
depmod -a -b /work/rd "${VER}"
rm -f /work/ramdisk-new.zst
(cd /work/rd && find . -print0 | sort -z | cpio --null --quiet -R 0:0 -o -H newc | zstd -19 -T0 -o /work/ramdisk-new.zst)
ls -lh /work/ramdisk-new.zst

log "pack boot.img"
python3 - << PY
import hashlib, pathlib, struct
page = ${PAGE}
kernel = pathlib.Path("${VMLINUZ}").read_bytes() + pathlib.Path("${DTB}").read_bytes()
ramdisk = pathlib.Path("/work/ramdisk-new.zst").read_bytes()
if kernel.find(bytes.fromhex("d00dfeed")) < 0:
    raise SystemExit("dtb was not appended")
cmdline = "${CMDLINE}".encode()
if len(cmdline) > 511:
    raise SystemExit("cmdline too long")

def align(size):
    return (size + page - 1) & ~(page - 1)

header = bytearray(page)
header[0:8] = b"ANDROID!"
struct.pack_into(
    "<8I",
    header,
    8,
    len(kernel),
    0x80080000,
    len(ramdisk),
    0x82000000,
    0,
    0x80F00000,
    0x81E00000,
    page,
)
header[64:64 + len(cmdline)] = cmdline
digest = hashlib.sha1()
for blob in (kernel, ramdisk, b""):
    digest.update(blob)
    digest.update(struct.pack("<I", len(blob)))
header[576:596] = digest.digest()
blob = bytearray(header)
blob += kernel
blob += b"\x00" * (align(len(kernel)) - len(kernel))
blob += ramdisk
blob += b"\x00" * (align(len(ramdisk)) - len(ramdisk))
pathlib.Path("/out/boot.img").write_bytes(blob)
print("boot.img", len(blob))
PY

log "install package into rootfs copy"
cp -f /src/rootfs.img /work/rootfs.img
orig_bytes=$(stat -c %s /work/rootfs.img)
orig_blocks=$(dumpe2fs -h /work/rootfs.img | awk '/Block count:/ {print $3}')
echo "original rootfs $orig_bytes bytes, $orig_blocks blocks"
truncate -s +256M /work/rootfs.img
e2fsck -f -y /work/rootfs.img || test $? -le 2
resize2fs /work/rootfs.img
mount -o loop /work/rootfs.img /mnt/r
mount -t proc proc /mnt/r/proc
mount -t sysfs sysfs /mnt/r/sys
mount -t tmpfs tmpfs /mnt/r/dev
mkdir -p /mnt/r/dev/pts /mnt/r/tmp
mknod -m 666 /mnt/r/dev/null c 1 3
mknod -m 666 /mnt/r/dev/zero c 1 5
mknod -m 666 /mnt/r/dev/tty c 5 0
mknod -m 600 /mnt/r/dev/console c 5 1
cp -f "$DEB" /mnt/r/tmp/linux-image.deb
if ! chroot /mnt/r /usr/bin/dpkg -i /tmp/linux-image.deb; then
  echo "chroot dpkg failed, extracting package directly" >&2
  dpkg-deb -x /mnt/r/tmp/linux-image.deb /mnt/r
  cp -f /work/deb-control/md5sums /mnt/r/var/lib/dpkg/info/linux-image-${VER}.md5sums
fi
rm -f /mnt/r/tmp/linux-image.deb /mnt/r/usr/bin/qemu-aarch64-static /mnt/r/usr/bin/qemu-aarch64
if ! grep -q '^CONFIG_RPMSG_CTRL=y' /mnt/r/boot/config-${VER}; then
  echo "installed config is missing CONFIG_RPMSG_CTRL=y" >&2
  exit 1
fi
grep -n '^CONFIG_RPMSG_CTRL=' /mnt/r/boot/config-${VER}
if [ -x /panel/mifipanel ] && [ -f /panel/mifipanel.service ] && [ -d /panel/web ]; then
  log "install panel"
  install -d -m 755 /mnt/r/usr/local/bin /mnt/r/usr/local/share/mifipanel /mnt/r/var/lib/mifipanel
  install -m 755 /panel/mifipanel /mnt/r/usr/local/bin/mifipanel
  if [ ! -f /panel/offline/ttyd ]; then
    echo "缺少 /panel/offline/ttyd，网页终端没有程序可用。" >&2
    exit 1
  fi
  install -m 755 /panel/offline/ttyd /mnt/r/usr/local/bin/ttyd
  install -d -m 755 /mnt/r/usr/local/share/mifipanel/offline
  install -m 755 /panel/offline/ttyd /mnt/r/usr/local/share/mifipanel/offline/ttyd
  rm -rf /mnt/r/usr/local/share/mifipanel/web
  cp -a /panel/web /mnt/r/usr/local/share/mifipanel/web
  install -m 644 /panel/mifipanel.service /mnt/r/etc/systemd/system/mifipanel.service
  mkdir -p /mnt/r/etc/systemd/system/multi-user.target.wants
  ln -sfn ../mifipanel.service /mnt/r/etc/systemd/system/multi-user.target.wants/mifipanel.service
fi
log "install hostapd into rootfs"
hostapd_deb=""
for candidate in /panel/offline/hostapd_2.10-24_arm64.deb /src/offline/hostapd_2.10-24_arm64.deb /src/mifipanel/offline/hostapd_2.10-24_arm64.deb; do
  if [ -f "$candidate" ]; then
    hostapd_deb=$candidate
    break
  fi
done
if [ -z "$hostapd_deb" ]; then
  echo "刷机系统必须自带 hostapd。请把 mifipanel/offline/hostapd_2.10-24_arm64.deb 挂到 /panel/offline/。" >&2
  exit 1
fi
cp -f "$hostapd_deb" /mnt/r/tmp/hostapd.deb
chroot /mnt/r /usr/bin/dpkg -i /tmp/hostapd.deb
rm -f /mnt/r/tmp/hostapd.deb
install -d -m 755 /mnt/r/usr/local/share/mifipanel/offline
install -m 644 "$hostapd_deb" /mnt/r/usr/local/share/mifipanel/offline/hostapd_2.10-24_arm64.deb
mkdir -p /mnt/r/etc/systemd/system
ln -sfn /dev/null /mnt/r/etc/systemd/system/hostapd.service
rm -f /mnt/r/etc/systemd/system/multi-user.target.wants/hostapd.service
test -x /mnt/r/usr/sbin/hostapd
test -x /mnt/r/usr/sbin/hostapd_cli
log "usb comes up as windows rndis"
usb_src=""
for candidate in /recipe/mifipanel-usb.sh /src/mifipanel-usb.sh; do
  if [ -f "$candidate" ]; then
    usb_src=$candidate
    break
  fi
done
if [ -z "$usb_src" ]; then
  echo "缺少 mifipanel-usb.sh。请把 image/debian/UFI003_MB_V02 挂到 /recipe。" >&2
  exit 1
fi
usb_dir=$(dirname "$usb_src")
install -d -m 755 /mnt/r/usr/local/sbin /mnt/r/etc/systemd/system/openstick-gc-startup.service.d /mnt/r/etc/NetworkManager/system-connections
install -m 755 "$usb_src" /mnt/r/usr/local/sbin/mifipanel-usb.sh
install -m 644 "$usb_dir/windows-rndis.conf" /mnt/r/etc/systemd/system/openstick-gc-startup.service.d/windows-rndis.conf
install -m 600 "$usb_dir/usb-failsafe.nmconnection" /mnt/r/etc/NetworkManager/system-connections/usb-failsafe.nmconnection
install -m 600 "$usb_dir/cellular.nmconnection" /mnt/r/etc/NetworkManager/system-connections/cellular.nmconnection
ln -sfn /dev/null /mnt/r/etc/systemd/system/openstick-sim-changer.service
rm -f /mnt/r/etc/systemd/system/default.target.wants/openstick-sim-changer.service \
  /mnt/r/etc/systemd/system/multi-user.target.wants/openstick-sim-changer.service \
  /mnt/r/etc/systemd/system/multi-user.target.wants/ssh.service
if [ -f /panel/grow-rootfs.service ]; then
  install -m 644 /panel/grow-rootfs.service /mnt/r/etc/systemd/system/grow-rootfs.service
  mkdir -p /mnt/r/etc/systemd/system/local-fs.target.wants
  ln -sfn ../grow-rootfs.service /mnt/r/etc/systemd/system/local-fs.target.wants/grow-rootfs.service
fi
umount /mnt/r/dev
umount /mnt/r/proc
umount /mnt/r/sys
umount /mnt/r
e2fsck -f -y /work/rootfs.img || test $? -le 2
if resize2fs /work/rootfs.img "$orig_blocks"; then
  truncate -s "$orig_bytes" /work/rootfs.img
else
  min=$(resize2fs -P /work/rootfs.img | awk '{print $NF}')
  echo "shrink rootfs to $min blocks"
  resize2fs /work/rootfs.img "$min"
  bsize=$(dumpe2fs -h /work/rootfs.img | awk '/Block size:/ {print $3}')
  truncate -s "$((min * bsize))" /work/rootfs.img
fi
e2fsck -f -y /work/rootfs.img || test $? -le 2
cp -f /work/rootfs.img /out/rootfs.img
ls -lh /out/boot.img /out/rootfs.img
log "done"
