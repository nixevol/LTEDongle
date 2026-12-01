# devices

刷机用的型号资料。每个子目录是一个型号，里面是 `device.conf` 和 `images/`。

`device.conf` 描述芯片、下载模式的 USB 标识和分区布局。`images/` 是分区表、引导、`boot.img` 和 `rootfs.img`。刷机时按目标硬盘改写分区表，`rootfs` 延伸到盘尾。

## 已有型号

| 型号 | 芯片 |
|---|---|
| UFI003_MB_V02 | MSM8916 |

增加新型号时新增一个目录，放上 `device.conf` 和对应镜像。
