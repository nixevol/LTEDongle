# MiFiPanel

设备上的 Web 管理后台，用来管理热点、流量、短信、IMEI 和系统设置。

Windows 上交叉编译，链接器在 `target\zig`：

```powershell
$zig = "E:\code\LTEDongle\mifipanel\target\zig\zig-x86_64-windows-0.14.1"
$env:CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER = Join-Path $zig "aarch64-linux-gnu-gcc.exe"
$env:CC_aarch64_unknown_linux_gnu = $env:CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER
$env:AR_aarch64_unknown_linux_gnu = Join-Path $zig "aarch64-linux-gnu-ar.exe"
cargo build --release --target aarch64-unknown-linux-gnu --offline
```

产物是 `target\aarch64-unknown-linux-gnu\release\mifipanel`，再用 Flasher 的 `package-release.ps1` 打进刷机目录。
