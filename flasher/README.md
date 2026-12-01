# Flasher

Windows 刷机工具。设备进入 9008 后按型号资料写入分区，系统起来后可以通过 ADB 安装面板。

型号资料在 [devices](devices/README.md)。

```powershell
cargo build --release
.\package-release.ps1 -Release ..\dist\UFI003_MB_V02_Flasher
```

面板需要先在 `mifipanel` 交叉编译。打包结果是 `dist\UFI003_MB_V02_Flasher`。
