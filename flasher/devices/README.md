# devices

刷机用的型号资料。一个子目录是一个型号，里面是 `device.conf` 和 `images/`。

`device.conf` 写芯片、9008 的 USB 标识和分区。`images/` 放分区表、引导、`boot.img` 和 `rootfs.img`。刷机时按目标硬盘改写分区表，`rootfs` 延伸到盘尾。

## 目前有的型号

| 型号 | 芯片 |
|---|---|
| UFI003_MB_V02 | MSM8916 |

不同芯片、不同板子各建一个目录，放上 `device.conf` 和镜像。
