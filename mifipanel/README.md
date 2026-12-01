# MiFiPanel

MiFiPanel 是运行在设备 Debian 系统上的 Rust 服务和网页管理面板，面向随身 WiFi、CPE 和类似蜂窝设备。它提供热点、蜂窝网络、流量、短信、IMEI 及系统相关管理能力，并可由 Flasher 在设备启动后通过 ADB 安装。

## 组件和依赖

- Rust 2021 项目，服务端使用 Axum/Tokio，网页静态资源位于 `web/`。
- `mifipanel.service`：systemd 服务文件。
- `offline/`：面板安装和镜像制作需要的文件，包括 `ttyd` 和 `hostapd` arm64 Debian 包。
- 目标平台为 Debian 13 arm64；从 Windows 构建需要 Rust、Cargo 和 Zig 交叉工具链。

## Windows 交叉编译

先安装 Rust 目标：

```powershell
rustup target add aarch64-unknown-linux-gnu
```

在 `mifipanel` 目录执行。`$zig` 指向包含 `aarch64-linux-gnu-gcc.exe` 和 `aarch64-linux-gnu-ar.exe` 的 Zig 交叉工具链目录：

```powershell
$zig = (Resolve-Path .\target\zig\zig-x86_64-windows-0.14.1).Path
$env:CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER = Join-Path $zig 'aarch64-linux-gnu-gcc.exe'
$env:CC_aarch64_unknown_linux_gnu = $env:CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER
$env:AR_aarch64_unknown_linux_gnu = Join-Path $zig 'aarch64-linux-gnu-ar.exe'
cargo build --release --target aarch64-unknown-linux-gnu
```

这里的 `aarch64-linux-gnu-gcc.exe` 和 `aarch64-linux-gnu-ar.exe` 是 Zig 对现有 gcc/ar 接口的封装，用于让 Cargo 使用交叉编译器和归档工具；它们不是另一套独立的系统工具链。命令默认允许 Cargo 获取依赖，不要添加 `--offline`，除非本机已经准备好完整缓存。

产物为 `target\aarch64-unknown-linux-gnu\release\mifipanel`。然后回到 [Flasher 文档](../flasher/README.md)，运行 `./package-release.ps1` 生成面板发布内容。

## 安装方式

- Flasher 发布包内的 `panel/` 可由 Windows 工具通过 ADB 安装。
- 也可将面板内容提供给 [image](../image/README.md) 的 `update-panel.sh`，把程序和资源写入现有 `rootfs.img`。
- 面板安装需要设备已启动并可用 ADB；镜像制作还需要 `ttyd`、`hostapd` 和网络配置文件齐全。
