# Flasher

Windows 刷机程序。按 `devices` 里的型号写入设备，不同芯片、不同板子各用自己的目录。系统起来之后，可以用 ADB 安装面板。

```powershell
cargo build --release
.\package-release.ps1 -Release ..\dist\UFI003_MB_V02_Flasher
```

面板要先在 `mifipanel` 里交叉编译。打包结果在 `dist\UFI003_MB_V02_Flasher`。
