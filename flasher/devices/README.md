# devices

一个子目录一个型号。程序读 `device.conf`，镜像在 `images/`。

现在是 `UFI003_MB_V02`（MSM8916）。

`device.conf` 里 `flash=` 是写入文件和起始扇区，`backup=` 是校准分区。`gpt_backup.bin` 的扇区只对模板盘有效，刷机时按真实硬盘改分区表，`rootfs` 扩到盘尾。

`images` 里是分区表、引导、`boot.img`、`rootfs.img`。`*.before-*` 是改镜像前的旧文件。`selected.txt` 是上次选的型号。校准备份在 flasher 的 `backup/`，按芯片号分目录。
