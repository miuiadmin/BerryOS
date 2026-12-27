# BerryOS

**简体中文** | [English](README.md)

[![CI](https://github.com/miuiadmin/BerryOS/actions/workflows/public-ci.yml/badge.svg)](https://github.com/miuiadmin/BerryOS/actions/workflows/public-ci.yml)
[![Release](https://img.shields.io/github/v/tag/miuiadmin/BerryOS?label=release&sort=semver)](https://github.com/miuiadmin/BerryOS/releases)

**为下一代个人计算打造的 Rust 微内核操作系统。**

BerryOS 用同一套微内核面向手表、手机、平板、电脑和无头服务器。各产品独立选择外壳和服务，不以手机界面为前提。当前可运行功能最完整的目标是 QEMU 上的 ARM64。

核心是 **Meihe（莓核）**：把调度、内存、进程间通信和能力权限检查留在内核，把文件系统、网络和驱动放到用户态。小内核不等于小系统；BerryOS 正在这套底座上构建自己的引导程序、图形桌面和应用 SDK。

## 架构亮点

- **能效从调度开始。** 处理器空闲时不必为周期性时钟节拍反复唤醒；用户态电源管理可以参与决策，让能耗不只是一项事后优化。
- **权限随能力句柄授予。** 服务通过内核校验的句柄访问资源，而不是默认共享权限。把驱动和系统服务放在用户态，也让它们与内核分属不同的故障域。
- **策略可以智能化，边界由内核掌握。** 用户态策略可以给出调度提示，也为 AI 辅助策略留出接口；最终的调度和资源约束仍由内核执行。

## 现在可以体验什么

- **ARM64 / QEMU `virt`** 是主要体验入口：从串口、`bsh` 和用户态服务，到 BerryBoot EFI 镜像与图形桌面。
- **x86_64** 已有最小启动移植，功能覆盖低于 ARM64。
- **实体设备**仍是移植方向。模拟器已实现的功能，不等于某款手表、手机或电脑已适配。

## 选择 BerryOS

[**打开下载中心 →**](https://miuiadmin.github.io/BerryOS/) · 选择来宾架构、下载原盘，拖入浏览器即可在本机校验 SHA-256，文件不会上传。

[下载发行镜像](https://github.com/miuiadmin/BerryOS/releases) · 先选虚拟机或设备的 **CPU 架构**，再选使用方式。镜像是可启动的 raw 硬盘，不是安装 ISO。`<版本>` 对应标签去掉开头的 `v`。

| 版本 | 架构 | 下载文件 | 启动后 |
| --- | --- | --- | --- |
| **BerryOS Desktop** | ARM64 | `berryos-<版本>-desktop-arm64.img` | 图形桌面，包含启动器、文件和设置 |
| **BerryOS Core** | ARM64 | `berryos-<版本>-core-arm64.img` | 直接进入 `bsh>`，不含图形服务 |
| BerryOS Core Preview | x86_64 | `berryos-<版本>-core-preview-x86_64.img` | 实验性 `mini>`，并非完整 `bsh` |
| BerryOS Core | x86_64 | `berryos-<版本>-core-x86_64.img` | 纯 Shell `bsh>` 产品盘，可配 FAT16 数据盘 |
| BerryOS Desktop（CI 闭环工件） | x86_64 | `berryos-<版本>-desktop-x86_64.img` | x86 桌面产品盘；运行期 GUI 证据另计 |
| BerryOS Diagnostics | x86_64 | `berryos-<版本>-diagnostics-x86_64.img` | 运行 EFI 硬件诊断，不是日常系统 |

**只下载一个版本**（Python 3.11+、`just`，无需登录 GitHub）。以下命令任选一条：

```sh
just download desktop       # ARM64 图形版
just download core@arm64    # ARM64 命令行版（Core）
just download core@x86_64   # x86_64 纯 Shell 命令行版（与 ARM64 Core 同名，按架构选；裸 core 会因二义被拒）
just download core-preview  # x86_64 预览版
just download diagnostics   # x86_64 诊断工具
```

默认下载与当前源码版本对应的标签。也可用 `just download core v0.2.1-beta.10 out/second` 指定标签和目录。工具只下载所选产品和配套校验文件，核对公开标签提交、成功的发布作业、GitHub 附件摘要、清单及盘内内容。通过后才生成 `out/downloads/<镜像名前缀>/`，并输出 `.img` 路径。已有目录不会被覆盖。beta.9 及以前请使用原发行页。

**校验下载：** 同一版本的镜像、启动日志、清单与 `.sha256` 使用同一文件名前缀。下载该前缀的所有文件和共享的 `build-record.json`，在同一目录运行 `shasum -a 256 -c <前缀>.sha256`。Linux 也可用 `sha256sum -c`。不要混用不同版本的构建记录。

**本地生成：** `just images` 一次构建当前发行版别到 `out/editions/local/`，并写入 `SHA256SUMS.txt`。再次构建可指定新目录，如 `just images out/editions/second`。需要两种架构的工具链，本地构建与 GitHub 发行附件分开保存。使用 `just export-vm-images core`（也可选 `desktop`、`core-preview`、`diagnostics`）或传入下载的 `.img`，在 `out/vm/` 生成同名 VDI、VMDK 和 QCOW2；这些转换不是新的发行变体。逐一比较虚拟磁盘内容，不覆盖已有磁盘；换目录使用 `just export-vm-images core '' out/second`。

**旧版与本地构建：** beta.9 及之前的公开附件沿用原名。`just image-gpt` 继续生成 `out/gpt/berryos.img`（Desktop）和 `out/gpt/berryos-shell.img`（Core）。两版共用 EFI 和内核，启动方式由根卷决定。构建路径、CI 产物键和 `etc/berry-variant` 是内部接口，不随公开名称变化。

发行流程用 `berry.beta-release.v1` 回执绑定精确合入提交、成功 public-main CI、构建记录和五枚 raw IMG 的 SHA-256；本地可用 `python3 -B tools/beta_release.py --self-test` 演练。VMware/VirtualBox 前台启动与键盘交互仍为 `NOT_PROVEN`；VDI/VMDK 转换只改变容器，不增加发行变体或形成厂商兼容声明。

### 用浏览器生成虚拟磁盘

打开[下载中心](https://miuiadmin.github.io/BerryOS/)，选择**来宾**架构，下载原始 IMG，再拖入校验框。SHA-256 匹配后可另存为 VDI 或单文件 VMDK，无需安装转换工具，文件不会上传。ARM64 beta.12 还可生成独立**空白**数据盘，分区可选 16～2047 MiB，页面默认 256 MiB。仅新建环境需要空盘，已有数据请继续复用原盘并关机备份。格式转换不改变处理器架构，也不代表 VMware 本体验收。

### ARM64 数据容量与离线迁移（beta.12）

`just core-data new.img 256` 或 `just desktop-data new.img 256` 可**新建** 256 MiB 数据分区。容量可选 16～2047 的整数 MiB，默认 16；另含 1 MiB 前导区，整盘最大 2 GiB。请用对应的 beta.12 系统盘。旧版数据盘仍可直接使用；容量变大不改变单文件和根目录项上限。

迁移前关机并备份**实际写入的数据盘**。若是独立 VDI，先用 `qemu-img convert -f vdi -O raw data.vdi backup.img` 导出到不存在的新文件。已有原始数据 IMG 则直接使用，勿传入系统盘。在该版本的源码目录执行：

```sh
python3 tools/migrate_profile.py core backup.img larger.img --size-mib 256
just export-vm-images larger.img larger ./new-volume
```

Desktop 把 `core` 换为 `desktop`。工具只读旧版 16 MiB 分区，逐文件核验后才交付新盘。仅支持卷根目录的大写短名普通文件；子目录、长文件名、重复项和异常簇链会停止迁移。不做原地扩容。把新数据盘挂在端口 1，冷启动核实文件后再考虑归档旧备份。

### 原生 SATA 数据盘 · ARM64（自 v0.2.1-beta.11 起）

使用与 QEMU 相同的 IMG。实测布局：Apple Silicon 上的 VirtualBox 7.2.22，Other_arm64、EFI、1 核、2048 MiB、VMSVGA 32 MiB、USB xHCI 键盘和 USB Tablet，关闭网卡及串口，Intel AHCI 控制器设两个端口。只支持已测的高地址 MMIO 和 PCI 布局。安装 `just`、Python 3.11+ 和 `qemu-img`，在仓库根目录用**新目录**生成磁盘：

```sh
image=$(just download core)   # Desktop 请改用 desktop，下面用 desktop-data
pair="$HOME/BerryOS/Core-SATA"   # Desktop 使用另一目录
mkdir -p "$HOME/BerryOS" && mkdir "$pair" &&
  just core-data "$pair/data.img" &&
  just export-vm-images "$image" system "$pair" &&
  just export-vm-images "$pair/data.img" data-volume "$pair"
```

端口 **0** 挂 `system.vdi`，端口 **1** 挂 `data-volume.vdi`。转换只做一次，以后复用同一对盘。关机后备份实际写入的 **VDI**，而非最初的空白 IMG。勿热插拔。Core 用 `df` 确认 16334 KiB 后使用根目录大写 8.3 文件名（如 `NOTE.TXT`）；Desktop 可在设置第 3 页改语言或主题，返回主页，等待保存后重启。缺盘或错盘时可能仅使用内存。该示例默认使用独立 16 MiB FAT16 数据分区，不含系统分区写入、通用 SATA、物理硬件或 VMware。

### Desktop · 保存桌面偏好（ARM64 / QEMU virt）

需要带图形前端的 QEMU、AAVMF 和 Python 3.11+。启动原盘使用临时快照，偏好和布局写入构建目录外的独立数据盘：

```sh
image=$(just download desktop)  # 已有原盘时直接设置 image 为其路径
profile="$HOME/BerryOS/Desktop/data.img"
just desktop-data "$profile"   # 仅首次创建，不覆盖已有盘
just run-desktop "$image" "$profile"
```

在设置第 3 页切换主题或语言，返回主页，等待写入完成并退出 QEMU。重新运行最后一条命令即可复用偏好。关机后备份数据盘（默认整盘 17 MiB），勿与 Core 混用。`just smoke-desktop-data "$image"` 在新目录创建两张测试盘，通过四次冷启动（A/A/B/A）核对 FAT 文件和屏幕。验证范围是桌面偏好，不代表所有应用数据、异常断电恢复或其他虚拟机的 SATA 持久化。

### Core · 独立持久化数据盘（ARM64 / QEMU virt）

准备好 Python 3.11+、QEMU 和 AAVMF 固件后，在仓库根目录执行：

```sh
image=$(just download core)     # 已有 Core 原盘时直接设置 image 为其路径
just core-data                 # 仅首次创建 out/core-data.img，不覆盖已有盘
just run-core "$image"         # 以后复用此命令和同一张数据盘
```

在 `bsh>` 执行 `df`，确认 `/dev/root` 容量为 16334 KiB，再执行 `run echo hello > NOTE.TXT`。等提示符重新出现，按 Ctrl+A，松开后按小写 x 退出。再次启动后用 `cat NOTE.TXT` 读回。使用根目录全大写 8.3 文件名；小写名称可能只保存在 RAM。默认数据盘共 17 MiB，含 16 MiB FAT16 分区。关机后备份；避免放在会被清理的目录，长期使用可将 `just core-data` 和 `just run-core "$image"` 的最后一个参数分别设为同一外部路径，例如 `~/BerryOS/Core/data.img`。

系统原盘仅以快照启动。`just smoke-core-data "$image"` 在全新测试目录创建另一张盘并执行六次冷启动，不使用个人数据。这里验证的是 VirtIO-MMIO，不代表 VirtualBox SATA、VMware、Desktop 或异常断电恢复。

## 快速上手

ARM64 / QEMU 路径需要 Git、`just`、`qemu-system-aarch64`、Python 3.11 或更新版本，以及通过 `rustup` 管理的 Rust。macOS 使用 Homebrew 时，可以用 `brew install qemu just python bash` 安装 QEMU、`just` 和 Python；配方优先使用 Homebrew 的 bash 5，而不是系统自带的 bash 3.2。Rust 版本由 [`rust-toolchain.toml`](rust-toolchain.toml) 固定。

```sh
git clone https://github.com/miuiadmin/BerryOS.git
cd BerryOS
rustup target add aarch64-unknown-none aarch64-unknown-linux-musl
just run
```

`just run` 启动莓核，进入 QEMU 串口控制台。Apple Silicon 上默认走 Hypervisor.framework 硬件虚拟化（接近原生速度）；
Linux aarch64 宿主且有 `/dev/kvm` 时走 KVM；其余平台纯模拟（TCG）。`ACCEL=auto|hvf|kvm|tcg` 可在共用同一条机器行的
六个 `run*` 配方（`run`、`run-smp`、`run-rootfs`、`run-rootfs-cli`、`run-release`、`run-efi`）上强制指定；`run-el2` 与
`run-x86` 保持各自形态。非 TCG 后端会经固件键告知来宾，`hvf` 另跳过开机自检——要看完整 TCG 基线用 `ACCEL=tcg just run`。
想进一步体验来宾命令行和系统服务，运行 `just run-rootfs`。

| 想做什么 | 入口 |
| --- | --- |
| 检查本机设备工具 | `just berry doctor`，用于宿主环境诊断，不是启动测试。 |
| 体验图形桌面 | [Berry CLI 与设备指南](tools/berry/README.md)，包含镜像、启动器和桌面说明。 |
| 检查系统调用 ABI 生成件 | `just abi-check`。 |
| 开发 `.bap` 应用 | [应用开发指南](docs/应用开发指南.md)和 [Rust SDK 源码](user/berry-sdk/)。 |
| 跑测试 | `just smoke`（QEMU 启动断言）与 `just test-host`（宿主单元测试，需要 `cargo-nextest`），与 CI 是同一批配方。 |

## 设计与源码

设计文档以中文为主，可以从[系统调用 ABI](docs/系统调用ABI设计-v1.0.md)或[调度器设计](docs/调度器设计-v1.2.md)开始。

- `kernel/`、`mm/`、`sched/`、`arch/`：内核、内存管理、调度和架构支持。
- `bootloader/`、`drivers/`、`user/`：BerryBoot、用户态驱动、系统服务、应用和 SDK。
- `tools/`：构建、测试、打包和设备工具。

## 参与贡献

BerryOS 产品就在本仓开发。可以[开 issue](https://github.com/miuiadmin/BerryOS/issues) 讨论需求，也可以直接向 `main` [提交 PR](https://github.com/miuiadmin/BerryOS/compare)。[贡献指南](CONTRIBUTING.md)说明合并前必须通过哪些检查，以及到哪里获取已验证启动的镜像。漏洞请按 [SECURITY.md](SECURITY.md) 私下报告。

## 许可证

BerryOS 采用 [Apache-2.0](LICENSE) 许可证。随附的第三方代码和字体保留各自的许可证与声明，参见 [Berry CLI 的第三方声明](tools/berry/README.md)和[字体许可证](user/berry-gfx/fonts/)。
