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

完成镜像制作并把 `boot.img`、`rootfs.img` 复制到 `devices\UFI003_MB_V02\images\` 后，再编译刷机程序并进行最终打包：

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

## 刷写内容

`UFI003_MB_V02` 配置描述 MSM8916、Qualcomm 9008 USB 标识、eMMC 分区和 loader。刷写前可备份基带相关分区或整盘；刷写时会按实际存储介质调整 GPT 备份位置，写入 `cdt`、引导组件、`boot.img` 和 `rootfs.img`。请确认目标设备和镜像型号一致，并保留重要备份。

设备启动后，工具通过 `adb` 传输面板程序、网页、服务文件和离线依赖；`fastboot` 用于检测 bootloader 设备和执行支持的重启/进入 9008 操作。
