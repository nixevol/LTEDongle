# Flasher

Flasher 是 Windows 刷机工具，提供设备识别、分区备份、镜像写入和重启功能。当前支持的型号及刷写方式见[设备列表](devices/README.md)。设备进入 Debian 后，可通过 ADB 安装或更新 MiFiPanel。

## 准备环境

- 从源码构建需要 Rust、Cargo、PowerShell 和与 Rust 主机目标匹配的 Windows C/C++ 工具链（MSVC 目标使用 Visual Studio Build Tools）。
- 使用 ADB 或 fastboot 时，安装 [Android SDK Platform-Tools](https://developer.android.com/tools/releases/platform-tools)，并将其目录加入 `PATH`。
- 打包前，确认 `flasher/runtime/` 中已有 Python、EDL 运行时和型号所需的 loader，`flasher/drivers/` 中有对应驱动。打包脚本只复制这些文件，不负责下载。

## 构建与打包

先按 [MiFiPanel 文档](../mifipanel/README.md) 编译面板，然后在 `flasher` 目录运行：

```powershell
./package-release.ps1
```

该命令不编译 Rust 程序，也不要求已有 `flasher.exe`。它会检查面板产物、网页、服务文件、离线依赖和 `ttyd`，生成 `flasher\panel` 及 `flasher\dist\panel.zip`。

现成镜像从 [GitHub Release](https://github.com/nixevol/LTEDongle/releases) 下载 `<型号>-images-<版本>.tar.xz`，解压到 `flasher/devices/`。当前 `UFI003_MB_V02` 为 `v261202-5`。自行制作的镜像也放在同一 `images/` 目录，文件名以该型号的 `device.conf` 为准。以下以 `UFI003_MB_V02` 的发布目录为例，在 `flasher` 目录编译并打包：

```powershell
cargo build --release
./package-release.ps1 -Release ..\dist\UFI003_MB_V02_Flasher
```

最终发布目录包含：

- `flasher.exe`
- `runtime/`（Python、EDL 运行时和 loader）
- `devices/`（型号配置和镜像）
- `drivers/`（Windows USB 驱动）
- `panel/`（面板程序、页面、服务文件和离线文件）

## 刷写与备份

Flasher 按所选型号的配置识别设备、备份分区并写入镜像。刷写方式、备份范围和分区布局因型号而异，见[设备资料](devices/README.md)。刷写前请核对板号与镜像，并保留原机备份。
