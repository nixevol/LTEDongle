# LTEDongle

LTEDongle 为随身 WiFi、Modem Stick、CPE 等设备提供可刷写的 Debian 系统、设备端管理面板和刷机工具。

## 能做什么

- 生成设备启动镜像和 Debian 根文件系统镜像。
- 在 Windows 上备份、刷写和重启受支持的设备。
- 设备启动后通过 ADB 安装或更新 MiFiPanel。
- 通过网页管理热点、蜂窝网络、流量、短信、IMEI 和相关系统设置。

## 组件

- [`image/`](image/README.md)：内核、镜像制作配方和设备启动所需的网络配置。
- [`mifipanel/`](mifipanel/README.md)：运行在设备上的 Rust 服务和网页资源。
- [`flasher/`](flasher/README.md)：Windows Rust 刷机程序、EDL 运行时、驱动和型号资料。
- [`flasher/devices/`](flasher/devices/README.md)：每个支持型号的芯片、USB 标识、分区、loader 和镜像文件。

## 当前支持的型号

| 型号 | 芯片 | 系统 | 刷写方式 |
| --- | --- | --- | --- |
| `UFI003_MB_V02` | Qualcomm MSM8916 | Debian 13（arm64） | 9008/EDL |

## 构建顺序

1. [编译 MiFiPanel](mifipanel/README.md)，再按 [Flasher 打包说明](flasher/README.md) 生成 `flasher/panel`。
2. 准备镜像：从 [GitHub Release](https://github.com/nixevol/LTEDongle/releases) 下载 `<型号>-images-<版本>.tar.xz`，解压到 `flasher/devices/`；或 [自行制作](image/README.md) 后放入对应型号的 `images/`。当前 `UFI003_MB_V02` 为 `v261202-4`。
3. [编译并打包 Flasher](flasher/README.md)，生成包含镜像和面板的刷机目录。

镜像脚本会使用现有的 `boot.img` 和 `rootfs.img` 作为底包：`build-image.sh` 更新内核和系统内容，不从零生成可启动设备布局。需要面板时，可在现有 `rootfs.img` 上运行 `update-panel.sh`，或由 Flasher 在设备已启动后通过 ADB 安装。

## 使用前提

构建镜像需要 Docker，并在容器中使用 Debian 13（`debian:trixie`）及脚本自动安装的 Debian 构建工具。Windows 端构建需要 Rust/Cargo、PowerShell 和可用的 Windows C/C++ 构建环境；MiFiPanel 还需要 arm64 交叉编译器，具体方式见其文档。

刷机工具的运行环境、驱动及 ADB、fastboot 的准备方法见 [Flasher 文档](flasher/README.md)。
