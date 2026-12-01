# LTEDongle

随身 WiFi 的 Debian 系统、管理面板和 Windows 刷机工具。

MiFiPanel 跑在设备上，用来管理热点、流量、短信和系统。

Flasher 跑在 Windows 上，把引导和系统写入设备，也可以在开机后安装面板。

## 目前支持的设备

| 型号 | 芯片 |
|---|---|
| UFI003_MB_V02 | MSM8916 |

后面会加不同芯片、不同板子。新型号在 `flasher/devices` 里加一套资料，内核和镜像放在 `image` 里对应的目录。

## 目录

| 目录 | 内容 |
|---|---|
| `flasher` | 刷机程序 |
| `mifipanel` | 管理面板 |
| `image` | 内核和做镜像的脚本 |
