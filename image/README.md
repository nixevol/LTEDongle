# image

这里存放各型号的内核源码、镜像构建脚本和系统配置。下面以 `debian/UFI003_MB_V02`（Debian 13 arm64）为例。

## 配方内容

- `kernel/`：内核源码。
- `build-kernel.sh`：在 Debian 容器中使用 arm64 交叉工具链编译 Linux 内核 Debian 包。
- `build-image.sh`：读取内核包，以现有 `boot.img`、`rootfs.img` 为底包生成更新后的镜像。
- `update-panel.sh`：更新现有 `rootfs.img` 中的面板、离线依赖和蜂窝连接配置，不改变镜像文件大小。
- `mifipanel-usb.sh`、网络配置文件：设备启动后的 USB 网络、ADB 和蜂窝连接配置。

## 构建环境

需要 Docker（Linux 容器）和可访问的 Debian 软件源。脚本在 `debian:trixie` 中安装所需工具。制作镜像时需要 `--privileged`，因为脚本会挂载文件系统并创建设备节点。

`build-image.sh` 从 `/src` 读取只读底包，从 `/kernel` 读取内核包，并把结果写入独立的 `/out`；它不会修改底包。脚本会从旧 `boot.img` 解出 ramdisk，更新其中的模块后重新使用；如果新内核与底包中已有内核相同，会停止以避免无意义重建。

## 构建流程

以下命令在仓库根目录执行。先编译内核包。Windows 上将 `.git` 挂到 `/repo.git`，脚本会从当前提交导出内核源码，不依赖 Windows 能否检出全部内核文件。

```powershell
docker run --rm `
  -v "${PWD}/image/debian/UFI003_MB_V02:/recipe:ro" `
  -v "${PWD}/image/debian/UFI003_MB_V02/dist:/out" `
  -v "${PWD}/.git:/repo.git:ro" `
  debian:trixie bash /recipe/build-kernel.sh
```

先按 [Flasher 文档](../flasher/README.md) 生成 `flasher/panel`，再建立独立输出目录并制作镜像：

```powershell
New-Item -ItemType Directory -Force .\image\debian\UFI003_MB_V02\dist\image-out | Out-Null
docker run --rm --privileged `
  -v "${PWD}/image/debian/UFI003_MB_V02:/recipe:ro" `
  -v "${PWD}/flasher/devices/UFI003_MB_V02/images:/src:ro" `
  -v "${PWD}/image/debian/UFI003_MB_V02/dist/image-out:/out" `
  -v "${PWD}/image/debian/UFI003_MB_V02/dist:/kernel:ro" `
  -v "${PWD}/flasher/panel:/panel:ro" `
  debian:trixie bash /recipe/build-image.sh
```

脚本从 `/kernel/` 读取指定版本的 `linux-image` Debian 包，从 `/src/boot.img` 和 `/src/rootfs.img` 读取底包，并将结果写到 `/out/boot.img`、`/out/rootfs.img`。底包来自该型号的 [GitHub Release](https://github.com/nixevol/LTEDongle/releases) 镜像包，解压到 `flasher/devices/UFI003_MB_V02/images/`。确认输出后，用新的 `boot.img` 和 `rootfs.img` 替换该目录中的同名文件，再按 [Flasher 文档](../flasher/README.md) 编译并最终打包。

只更新面板时，可运行：

```powershell
docker run --rm `
  -v "${PWD}/flasher/devices/UFI003_MB_V02/images:/img" `
  -v "${PWD}/flasher/panel:/panel:ro" `
  -v "${PWD}/image/debian/UFI003_MB_V02:/recipe:ro" `
  debian:trixie sh /recipe/update-panel.sh
```

`/img` 必须包含 `rootfs.img`，`/panel` 必须来自 Flasher 面板打包准备阶段并包含面板程序、`web/`、服务文件和离线文件；该脚本只更新现有根文件系统。
