# image

内核源码和制作刷机镜像的脚本。型号目录是 `debian/UFI003_MB_V02`。

- `kernel`：内核源码
- `build-kernel.sh`：编译内核包
- `build-image.sh`：用内核包生成 `boot.img` 和 `rootfs.img`
- `update-panel.sh`：把新面板写进现成的 `rootfs.img`
- `mifipanel-usb.sh`：开机时配置 USB 网卡和 ADB
- `windows-rndis.conf`：USB 开机服务的配置
- `usb-failsafe.nmconnection`：USB 网卡地址
- `cellular.nmconnection`：蜂窝拨号

编好的 `boot.img` 和 `rootfs.img` 放到 `flasher/devices/<型号>/images`。

Windows 上不能直接编译这份内核。把仓库的 `.git` 挂进容器，用 `build-kernel.sh` 编译。
