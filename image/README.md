# image

内核和做镜像的脚本。型号目录：`debian/UFI003_MB_V02`。

- `kernel`：内核源码
- `build-kernel.sh`：在 Debian 容器里编内核包
- `build-image.sh`：内核包做成 `boot.img` 和 `rootfs.img`
- `update-panel.sh`：只换现成 `rootfs.img` 里的面板
- `mifipanel-usb.sh`：开机配置 USB 网卡和 ADB，会装进系统
- `windows-rndis.conf`：USB 开机服务改跑上面的脚本
- `usb-failsafe.nmconnection`：USB 网卡地址
- `cellular.nmconnection`：蜂窝自动拨号，面板也会读

`build-image.sh` 重做整套镜像。`update-panel.sh` 只换面板。终端程序都从 `panel/offline/ttyd` 取。

`dist` 是编译产物，不入库。做好的 `boot.img`、`rootfs.img` 放到 `flasher/devices/<型号>/images`。

Windows 检不出内核里的个别路径。编译时把仓库 `.git` 挂进容器，由 `build-kernel.sh` 导出源码。
