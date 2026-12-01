# Flasher

Windows 刷机程序。整机写入走 9008，按真实硬盘改分区表，`rootfs` 扩到盘尾。

9008 列表：右键备份、刷机。还在 9008 时可以重启进系统，否则该项禁用。

ADB 列表：校准标记、安装面板、重启、进 9008。进 9008 先 `adb reboot bootloader`，再试 `fastboot oem edl`，不认就试 `fastboot oem reboot-edl`，都不行就重启回系统并提示失败。

bootloader 设备也在这个列表里，状态是 `bootloader模式`。右键只有重启到系统、重启到 9008。

设备重新出现后不保留上次的状态。

```powershell
cargo build --release
.\package-release.ps1 -Release ..\dist\UFI003_MB_V02_Flasher
```

面板要先交叉编译。`runtime` 是本机的 EDL 和 Python，不入库。程序开着时换不了 exe，关掉再开。
