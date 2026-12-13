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

## 启动镜像

BerryOS **按来宾架构与系统形态发布通用 raw `.img` 原盘**，不按虚拟化软件分别打包。[Release 工作流](https://github.com/miuiadmin/BerryOS/actions/workflows/release.yml)在 QEMU／AAVMF EFI 实靴两种 AArch64 镜像，并在 QEMU／OVMF 实靴 x86_64 EFI 诊断盘与预览盘：

| 来宾架构 | raw 原盘 | 已验启动行为 |
| --- | --- | --- |
| AArch64（ARM64） | `berryos.img` — 完整版 | EFI 引导冒烟；镜像含 GUI 组件 |
| AArch64（ARM64） | `berryos-shell.img` — 纯 Shell | EFI 直接进入串口 `bsh`；CI 执行命令并检查 GUI 组件缺席 |
| x86_64 | `berryos-x86_64.img` — EFI bring-up 盘 | OVMF 经商品 UEFI 固件自举 `berrydump` 诊断链（串口上报 q35 设备事实）；x86_64 产品 shell 是 x86 EFI 线的在途收敛目标 |
| x86_64 | `berryos-x86_64-shell-preview.img` — GPT 预览 | QEMU 分别验证无 COM1 的 SATA/GOP/PS2 和无显卡的 USB/串口，进入 `mini>` 并运行两个指定前台程序。不是产品 `bsh`，也不是 beta.5 附件。 |

从 [Release 页](https://github.com/miuiadmin/BerryOS/releases)下载；`main` 的 `berryos-image`、历史产物键 `berryos-shell-vm` 、`berryos-x86-vm` 与 `berryos-x86-shell-preview` 也保留原盘和回执。已发布标签附件保留原样。

在源码树运行 `just image-gpt`，可在 `out/gpt/` 一次生成两张 ARM64 原盘。两者共用内核和 BerryBoot，使用 GPT、FAT32 EFI 系统分区和 512 字节逻辑扇区。Shell 版由根卷中的 `etc/berry-variant` 选择交互模式，无需在宿主设置 `noktest` 或 `demo-face`。`just smoke-gpt` 在 AAVMF 上检查两种 Shell 拓扑和完整版。早期标签仍使用各自原有的盘格式。

Parallels Desktop 27（Apple Silicon，单核、1 GiB）已用 beta.4 发布版 Shell 盘实测：窗口显示真实 `bsh>`，通过双向串口执行命令。该标签不含窗口 USB 键盘驱动。该结果不代表桌面支持，也不代表其他虚拟机已通过验收。

不同虚拟机使用同一来宾架构的原盘。若某工具要求另一种容器，可用 `just export-vm-images <image.img>` 在本地转换；转换不改变来宾架构，也不是启动兼容证明。VMware、VirtualBox 要分别从同一来宾构建启动，在窗口直接看到 `bsh>`、用键盘执行命令并见到结果；串口注入不算通过。

**窗口键盘测试（ARM64 beta.5 与对应源码构建）：** 在已适配的 ARM64 ACPI 硬件布局上，Shell 可通过直连 USB HID 启动键盘和线性 GOP 控制台交互。在 Apple Silicon 安装 Parallels Desktop 27 及其命令行工具后，运行 `just image-gpt`，再执行 `python3 tools/smoke-arm64-window.py out/gpt/berryos-shell.img`。脚本新建单核、1 GiB 的临时虚拟机，核对原盘摘要，经虚拟键盘键入命令，串口只输出到文件。加 `--no-serial` 只抓屏，需人工确认。驱动当前只覆盖实测 PCI 控制器上直连的一个启动键盘，不涵盖任意 USB 控制器或集线器。已发布的 beta.4 原盘早于该驱动。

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
