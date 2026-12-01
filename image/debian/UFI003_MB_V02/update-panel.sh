#!/bin/sh
# 把打包好的面板（程序、终端、服务文件、页面）写进现成的 rootfs.img，不重做整个镜像。
# 镜像大小不变。先运行 flasher\package-release.ps1 生成 flasher\panel，再在仓库根目录执行：
#
#   docker run --rm -v "${PWD}\flasher\devices\UFI003_MB_V02\images:/img" `
#     -v "${PWD}\flasher\panel:/panel:ro" -v "${PWD}\image\debian\UFI003_MB_V02:/recipe:ro" `
#     debian:trixie sh /recipe/update-panel.sh
set -eu
IMG=/img/rootfs.img
PANEL=/panel
WEB_DEST=/usr/local/share/mifipanel/web

if ! command -v debugfs >/dev/null 2>&1; then
  export DEBIAN_FRONTEND=noninteractive
  apt-get update -qq
  apt-get install -y -qq e2fsprogs >/dev/null
fi
for need in "$IMG" "$PANEL/mifipanel" "$PANEL/mifipanel.service"; do
  [ -f "$need" ] || { echo "缺少 $need" >&2; exit 1; }
done
[ -d "$PANEL/web" ] || { echo "缺少 $PANEL/web" >&2; exit 1; }
[ -f "$PANEL/offline/ttyd" ] || { echo "缺少 $PANEL/offline/ttyd" >&2; exit 1; }

size_before=$(stat -c %s "$IMG")
cmds=/tmp/update-panel.cmds
: > "$cmds"
put() {
  # $1 本地文件，$2 镜像里的路径，$3 权限
  {
    echo "rm $2"
    echo "write $1 $2"
    echo "set_inode_field $2 mode $3"
    echo "set_inode_field $2 uid 0"
    echo "set_inode_field $2 gid 0"
  } >> "$cmds"
}
for dir in /usr/local/bin /usr/local/share /usr/local/share/mifipanel "$WEB_DEST"; do
  echo "mkdir $dir" >> "$cmds"
done
put "$PANEL/mifipanel" /usr/local/bin/mifipanel 0100755
put "$PANEL/offline/ttyd" /usr/local/bin/ttyd 0100755
if [ -d "$PANEL/offline" ]; then
  echo "mkdir /usr/local/share/mifipanel/offline" >> "$cmds"
  find "$PANEL/offline" -maxdepth 1 -type f | sort > /tmp/offline.list
  while read -r file; do
    name=$(basename "$file")
    mode=0100644
    if [ "$name" = "ttyd" ]; then
      mode=0100755
    fi
    put "$file" "/usr/local/share/mifipanel/offline/$name" "$mode"
  done < /tmp/offline.list
fi
put "$PANEL/mifipanel.service" /etc/systemd/system/mifipanel.service 0100644
( cd "$PANEL/web" && find . -type d | sort ) | while read -r dir; do
  [ "$dir" = "." ] || echo "mkdir $WEB_DEST/${dir#./}" >> "$cmds"
done
( cd "$PANEL/web" && find . -type f | sort ) > /tmp/web.list
while read -r file; do
  put "$PANEL/web/${file#./}" "$WEB_DEST/${file#./}" 0100644
done < /tmp/web.list

# 蜂窝拨号配置。网络管理器开机读到它，基带就绪后自动拨号。
CELL=/recipe/cellular.nmconnection
CELL_DEST=/etc/NetworkManager/system-connections/cellular.nmconnection
[ -f "$CELL" ] || { echo "缺少 $CELL。请把 image/debian/UFI003_MB_V02 挂到 /recipe。" >&2; exit 1; }
echo "mkdir /etc/NetworkManager" >> "$cmds"
echo "mkdir /etc/NetworkManager/system-connections" >> "$cmds"
put "$CELL" "$CELL_DEST" 0100600

# rm 和 mkdir 在目标不存在或已存在时会报错，属于正常情况；写得对不对由后面的逐个比对来判断。
debugfs -w -f "$cmds" "$IMG" >/tmp/update-panel.log 2>&1 || true

set +e
e2fsck -f -y "$IMG" >/tmp/fsck.log 2>&1
e2fsck -f -n "$IMG" >/tmp/fsck2.log 2>&1
clean=$?
set -e
[ "$clean" -eq 0 ] || { echo "文件系统检查没通过" >&2; tail -n 20 /tmp/fsck2.log >&2; exit 1; }

mkdir -p /tmp/out
check() {
  # $1 本地文件，$2 镜像里的路径
  rm -f /tmp/out/one
  debugfs -R "dump $2 /tmp/out/one" "$IMG" >/dev/null 2>&1
  cmp -s "$1" /tmp/out/one || { echo "写入后内容不一致：$2" >&2; exit 1; }
}
check "$PANEL/mifipanel" /usr/local/bin/mifipanel
check "$PANEL/offline/ttyd" /usr/local/bin/ttyd
debugfs -R "stat /usr/local/bin/ttyd" "$IMG" 2>/dev/null | grep -q "Mode:  0755" \
  || { echo "终端程序权限不是 755" >&2; exit 1; }
if [ -f /tmp/offline.list ]; then
  while read -r file; do
    name=$(basename "$file")
    check "$file" "/usr/local/share/mifipanel/offline/$name"
  done < /tmp/offline.list
  debugfs -R "stat /usr/local/share/mifipanel/offline/ttyd" "$IMG" 2>/dev/null | grep -q "Mode:  0755" \
    || { echo "离线终端程序权限不是 755" >&2; exit 1; }
fi
check "$PANEL/mifipanel.service" /etc/systemd/system/mifipanel.service
count=0
while read -r file; do
  check "$PANEL/web/${file#./}" "$WEB_DEST/${file#./}"
  count=$((count + 1))
done < /tmp/web.list
check "$CELL" "$CELL_DEST"
debugfs -R "stat $CELL_DEST" "$IMG" 2>/dev/null | grep -q "Mode:  0600" \
  || { echo "蜂窝连接配置权限不是 600，网络管理器会忽略它" >&2; exit 1; }
debugfs -R "stat /usr/local/bin/mifipanel" "$IMG" 2>/dev/null | awk '/Mode:/ {print "程序权限 " $0}'
debugfs -R "ls /etc/systemd/system/multi-user.target.wants" "$IMG" 2>/dev/null | tr -s ' \n' ' ' | grep -q mifipanel.service \
  || { echo "镜像里面板没有设成开机启动" >&2; exit 1; }
size_after=$(stat -c %s "$IMG")
[ "$size_before" = "$size_after" ] || { echo "镜像大小变了：$size_before -> $size_after" >&2; exit 1; }
echo "已更新：程序、终端、服务文件、页面 $count 个；镜像大小 $size_after 字节，文件系统干净"
dumpe2fs -h "$IMG" 2>/dev/null | awk '/Free blocks/'
sha256sum "$PANEL/mifipanel" | awk '{print "程序 " $1}'
sha256sum "$PANEL/offline/ttyd" | awk '{print "终端 " $1}'
