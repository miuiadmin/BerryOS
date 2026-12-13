# BerryOS

**简体中文** | [English](README.md)

[![CI](https://github.com/miuiadmin/BerryOS/actions/workflows/public-ci.yml/badge.svg)](https://github.com/miuiadmin/BerryOS/actions/workflows/public-ci.yml)
[![Release](https://img.shields.io/github/v/tag/miuiadmin/BerryOS?label=release&sort=semver)](https://github.com/miuiadmin/BerryOS/releases)

**为下一代个人计算打造的 Rust 微内核操作系统。**

BerryOS 想回答一个问题：从腕上设备到桌面电脑，能否用同一套系统架构，把能效、安全隔离和智能调度从一开始就做进去？项目从资源约束更严苛的 ARM64 设备形态起步，以可穿戴、移动设备和桌面为长期方向。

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

每次 `main` 推送都会由 [Release 工作流](https://github.com/miuiadmin/BerryOS/actions/workflows/release.yml)构建两种整盘镜像，并在云端真实自举验收（QEMU + AAVMF EFI 固件）：

| 镜像 | 内容 | 自举验收 | 磁盘格式 |
| --- | --- | --- | --- |
| `berryos.img` | 完整版：内核 + rootfs（含 GUI 组件） | EFI 引导冒烟（boot 相） | `.img`（raw） |
| `berryos-shell.img` | **纯 shell 版**：内核 + CLI rootfs（`bsh`，不含 GUI 组件） | EFI 自举到 `bsh` 交互（`cli-efi` 腿：注入命令并断言回显） | `.img` + `.vmdk` + `.vdi` + `.qcow2` |

纯 shell 版就是「服务器模式」的 BerryOS：开机直接进 `bsh` 命令行（串口控制台），卷里没有 GUI 组件（`type guifbd` 报 `not found`）。镜像下载入口：[Release 页](https://github.com/miuiadmin/BerryOS/releases)（打 `v*` 标签后）或每次 `main` 推送的 `berryos-image` / `berryos-shell-vm` workflow 产物。

**平台支持层级（如实声明，未验证的不写「支持」）：**

| 平台 | 状态 |
| --- | --- |
| QEMU（AArch64，含 AAVMF EFI） | **已验证**——CI 每次主线推送真实自举两种镜像 |
| VMware Fusion（Apple Silicon）/ VirtualBox 7+（Apple Silicon） | 磁盘格式与导入模板已备（`.vmdk` + `.vmx` / `.ovf`）；内核商品虚拟机设备面在路线图上——已实测的首个卡点：引导器的 fw_cfg 探测在无该设备的固件上直接中止（[#69](https://github.com/miuiadmin/BerryOS/issues/69)，经 Parallels ARM64 EFI VM 复现） |
| VMware / VirtualBox（x86_64 宿主） | 需 x86_64 完整移植（当前 x86_64 为最小内核启动移植）——路线图 |

`tools/export_vm_images.sh` 负责格式导出（转换零语义漂移——转回 raw 与源盘逐字节相等，自检已接入 `just test-host`）。本机导出任意镜像：`just export-vm-images out/berryos-cli.img`。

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
