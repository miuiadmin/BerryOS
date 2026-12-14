# BerryOS

**English** | [简体中文](README.zh-CN.md)

[![CI](https://github.com/miuiadmin/BerryOS/actions/workflows/public-ci.yml/badge.svg)](https://github.com/miuiadmin/BerryOS/actions/workflows/public-ci.yml)
[![Release](https://img.shields.io/github/v/tag/miuiadmin/BerryOS?label=release&sort=semver)](https://github.com/miuiadmin/BerryOS/releases)

**A Rust microkernel OS for the next generation of personal computing.**

BerryOS targets watches, phones, tablets, desktops and headless servers with one microkernel. A product selects its shell and services; a phone UI is not a prerequisite. The most complete runnable target today is ARM64 on QEMU.

At its core is **Meihe (莓核)**. Scheduling, memory, IPC, and capability enforcement stay in the kernel; file systems, networking, and drivers run in user space. The kernel stays small while BerryOS builds out its own bootloader, graphical desktop, and application SDK.

## Architecture highlights

- **Energy efficiency starts with scheduling.** Tickless idle avoids waking an idle processor just to service a periodic tick. User-space power management can participate in deciding when and how to spend energy.
- **Authority travels with capability handles.** Services access resources through handles checked by the kernel, rather than sharing ambient authority. Running drivers and services in user space also separates their failure domains from the kernel.
- **Intelligent policies, kernel-enforced limits.** User-space policies can supply scheduling hints, including hints from AI-assisted policies. The kernel retains control of scheduling and resource limits.

## What you can run

- **ARM64 on QEMU `virt`** is the primary way to try BerryOS, from the serial console, `bsh`, and user-space services to BerryBoot EFI images and the graphical desktop.
- **x86_64** has a minimal boot port, with less feature coverage than ARM64.
- **Physical devices** remain a porting direction. Emulator support does not imply support for a particular watch, phone, or PC.

## Boot images

BerryOS releases bootable **raw `.img` disks by guest architecture and system variant**, not by hypervisor. The [Release workflow](https://github.com/miuiadmin/BerryOS/actions/workflows/release.yml) builds and boots the two AArch64 images in QEMU with AAVMF EFI and the x86_64 EFI diagnostic and preview disks in QEMU with OVMF:

| Guest architecture | Raw image | Verified boot behavior |
| --- | --- | --- |
| AArch64 (ARM64) | `berryos.img` — full build | EFI boot smoke; the image includes GUI components |
| AArch64 (ARM64) | `berryos-shell.img` — Shell only | EFI boots straight to serial `bsh`; CI executes commands and checks that GUI components are absent |
| x86_64 | `berryos-x86_64.img` — EFI bring-up disk | OVMF boots the `berrydump` diagnostic chain through commodity UEFI firmware (q35 device facts over serial); the product shell on x86_64 is the in-flight convergence target of the x86 EFI line |
| x86_64 | `berryos-x86_64-shell-preview.img` — GPT preview | `mini>` with two pinned foreground programs, tested in QEMU over SATA/GOP/PS2 without COM1 and USB/serial without VGA. Not the product `bsh` or a beta.5 asset. |

Download from [Releases](https://github.com/miuiadmin/BerryOS/releases). For `main` builds, `berryos-image`, the historical `berryos-shell-vm`, `berryos-x86-vm`, and `berryos-x86-shell-preview` artifact keys contain the raw disks and their receipts. Existing tagged assets stay as published.

Run `just image-gpt` to build both ARM64 disks under `out/gpt/`. They share a kernel and BerryBoot, with GPT, a FAT32 EFI system partition and 512-byte logical sectors. The Shell rootfs selects interactive startup with `etc/berry-variant`; no host `noktest` or `demo-face` flags are required. `just smoke-gpt` checks the Shell disk with and without graphics and the full image under AAVMF. Earlier tags keep their original disk layout.

On Parallels Desktop 27 (Apple Silicon, 1 CPU, 1 GiB), the published beta.4 Shell disk displayed the live `bsh>` console in the VM window and ran commands over a duplex serial connection. This tag does not include window USB input or desktop support on this layout.

Use the same architecture-specific raw disk as the source for each hypervisor. If a hypervisor requires a different container, convert it locally with `just export-vm-images <image.img>`; conversion neither changes the guest architecture nor proves boot compatibility. VMware and VirtualBox window keyboard acceptance remains unverified: each must boot the same guest build to visible `bsh>` and execute a command using the window keyboard, without serial injection.

**Window keyboard test (ARM64 beta.5 and corresponding source builds):** on the supported ARM64 ACPI layout, the Shell uses a direct USB HID boot keyboard and a linear GOP console. With Parallels Desktop 27 on Apple Silicon and its CLI installed, run `python3 tools/smoke-arm64-window.py out/gpt/berryos-shell.img` after `just image-gpt`. The test uses a disposable one-CPU, 1 GiB VM, checks disk identity, types commands via virtual key events, and records output to a file (no serial input). Use `--no-serial` for a manual screenshot-only check. The driver supports a single root-port boot keyboard on the tested PCI controller, not arbitrary USB controllers or hubs. The published beta.4 disk predates this driver.

## Quick start

For the ARM64 QEMU path, install Git, `just`, `qemu-system-aarch64`, Python 3.11 or newer, and Rust through `rustup`. On macOS with Homebrew, `brew install qemu just python bash` supplies QEMU, `just`, and Python; the recipes prefer Homebrew's bash 5 over the stock bash 3.2. The Rust version is pinned in [`rust-toolchain.toml`](rust-toolchain.toml).

```sh
git clone https://github.com/miuiadmin/BerryOS.git
cd BerryOS
rustup target add aarch64-unknown-none aarch64-unknown-linux-musl
just run
```

`just run` boots Meihe to the QEMU serial console. On an Apple Silicon Mac it runs under Hypervisor.framework (near-native);
on a Linux aarch64 host with `/dev/kvm` it runs under KVM; anywhere else plain TCG. `ACCEL=auto|hvf|kvm|tcg` overrides the
choice on the six `run*` recipes that share one machine line (`run`, `run-smp`, `run-rootfs`, `run-rootfs-cli`, `run-release`,
`run-efi`); `run-el2` and `run-x86` keep their own shapes. Non-TCG backends tell the guest via a firmware key, and `hvf` also
skips the boot-time self-test — `ACCEL=tcg just run` shows the full TCG baseline. To explore the guest shell and system
services, run `just run-rootfs`.

| Goal | Entry point |
| --- | --- |
| Check the local device tooling | `just berry doctor` — host diagnostics, not a boot test. |
| Try the graphical desktop | [Berry CLI and device guide](tools/berry/README.md) — image, launcher, and desktop instructions. |
| Check generated syscall ABI files | `just abi-check`. |
| Write a `.bap` application | [Application development guide](docs/应用开发指南.md) and [Rust SDK source](user/berry-sdk/). |
| Run the test suites | `just smoke` (QEMU boot assertions) and `just test-host` (host unit tests; needs `cargo-nextest`) — the same recipes CI runs. |

## Design and source

Most design documents are in Chinese. Start with the [syscall ABI](docs/系统调用ABI设计-v1.0.md) or [scheduler design](docs/调度器设计-v1.2.md).

- `kernel/`, `mm/`, `sched/`, and `arch/`: kernel, memory management, scheduling, and architecture support.
- `bootloader/`, `drivers/`, and `user/`: BerryBoot, user-space drivers, services, apps, and SDK crates.
- `tools/`: build, test, packaging, and device tools.

## Contributing

BerryOS is developed here. [Open an issue](https://github.com/miuiadmin/BerryOS/issues) to discuss a change, or [open a pull request](https://github.com/miuiadmin/BerryOS/compare) against `main`. The [contribution guide](CONTRIBUTING.md) explains the required checks and where to find a verified boot image. Report vulnerabilities privately as described in [SECURITY.md](SECURITY.md).

## License

BerryOS is licensed under [Apache-2.0](LICENSE). Bundled third-party code and fonts retain their own licenses and notices; see the [Berry CLI notices](tools/berry/README.md) and [font licenses](user/berry-gfx/fonts/).
