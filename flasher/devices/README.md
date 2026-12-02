# 设备资料

`flasher/devices` 按型号存放刷机资料。`device.conf` 定义芯片、USB 标识、存储布局和刷写参数；`images/` 存放该型号需要的镜像。

镜像包在 [GitHub Release](https://github.com/nixevol/LTEDongle/releases)。将 `<型号>-images-<版本>.tar.xz` 解压到 `flasher/devices/`。当前 `UFI003_MB_V02` 为 `v261202-1`。包内 `VERSION` 和 `SHA256SUMS` 用于核对这份镜像。

## 当前支持的型号

| 型号 | 芯片 | 存储 | 刷写方式 | USB VID:PID |
| --- | --- | --- | --- | --- |
| `UFI003_MB_V02` | Qualcomm MSM8916 | eMMC | 9008/EDL | `05C6:9008` |

`UFI003_MB_V02` 的刷写文件包括 GPT、`cdt.bin`、`sbl1.mbn`、`rpm.mbn`、`tz.mbn`、`hyp.mbn`、`aboot.mbn`、`boot.img` 和 `rootfs.img`。

刷写时工具会根据目标设备的实际盘容量处理 GPT 备份表位置，并让 `rootfs` 分区按该容量扩展；设备启动后文件系统也会扩展到分区大小。`device.conf` 中的 GPT 备份扇区号只是模板盘位置，不代表所有设备的盘尾位置。请只使用与目标板型匹配的资料和镜像。

## 添加型号

为新的板型或芯片建立独立目录，并提供：

- 描述 USB 标识、芯片、存储介质、loader、分区和刷写项的 `device.conf`。
- 与该配置匹配的 `images/`，至少包括配置中引用的 GPT、引导文件、`boot.img` 和 `rootfs.img`。
- 对应的 Windows 驱动资料和可验证的启动特征（如果需要开机后的 ADB 自动关联）。

镜像由 [image 配方](../../image/README.md) 生成；面板由 [MiFiPanel](../../mifipanel/README.md) 构建并在 [Flasher](../README.md) 中打包。添加型号时不要复用另一块板的镜像或分区布局。
