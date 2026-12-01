# MiFiPanel

板子上的管理面板，1.3。页面编进二进制，语言文件在 `/usr/local/share/mifipanel/web`，数据在 `/var/lib/mifipanel`。

Windows 上交叉编译，链接器在 `target\zig`（不入库）：

```powershell
$zig = "E:\code\LTEDongle\mifipanel\target\zig\zig-x86_64-windows-0.14.1"
$env:CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER = Join-Path $zig "aarch64-linux-gnu-gcc.exe"
$env:CC_aarch64_unknown_linux_gnu = $env:CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER
$env:AR_aarch64_unknown_linux_gnu = Join-Path $zig "aarch64-linux-gnu-ar.exe"
cargo build --release --target aarch64-unknown-linux-gnu --offline
```

产物：`target\aarch64-unknown-linux-gnu\release\mifipanel`。之后用 flasher 的 `package-release.ps1` 收进刷机目录。

```text
mifipanel imeitool read
mifipanel imeitool save <15位IMEI>
mifipanel imeitool boot
```

`boot` 在调制解调器起来前按本机记录恢复 IMEI。校验和本机序列号一致才写基带。

终端程序用 `offline/ttyd`。镜像里装到 `/usr/local/bin/ttyd`，离线目录留一份，没有时面板自己装上。
