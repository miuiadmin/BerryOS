# BerryOS

**English** | [简体中文](README.zh-CN.md)

[![CI](https://github.com/miuiadmin/BerryOS/actions/workflows/public-ci.yml/badge.svg)](https://github.com/miuiadmin/BerryOS/actions/workflows/public-ci.yml)
[![Release](https://img.shields.io/github/v/tag/miuiadmin/BerryOS?label=release&sort=semver)](https://github.com/miuiadmin/BerryOS/releases)

**A Rust microkernel OS for the next generation of personal computing.**

BerryOS asks whether one system architecture can make energy efficiency, isolation, and intelligent scheduling work together, from the wrist to the desktop. It starts with resource-constrained ARM64 systems, with wearables, mobile devices, and desktops as long-term directions.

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

Every push to `main` builds two disk images in the [Release workflow](https://github.com/miuiadmin/BerryOS/actions/workflows/release.yml) and boots them for real in CI (QEMU + AAVMF EFI firmware):

| Image | Contents | Boot acceptance | Disk formats |
| --- | --- | --- | --- |
| `berryos.img` | Full build: kernel + rootfs (GUI components included) | EFI boot smoke (boot phase) | `.img` (raw) |
| `berryos-shell.img` | **Shell-only build**: kernel + CLI rootfs (`bsh`, no GUI components) | EFI boot to an interactive `bsh` (the `cli-efi` leg injects commands and asserts output) | `.img` + `.vmdk` + `.vdi` + `.qcow2` |

The shell-only image is BerryOS in "server mode": it boots straight into the `bsh` command line on the serial console, and the volume has no GUI components (`type guifbd` reports `not found`). Downloads: the [Releases page](https://github.com/miuiadmin/BerryOS/releases) (after a `v*` tag) or the `berryos-image` / `berryos-shell-vm` workflow artifacts of any `main` push.

**Platform support tiers (stated honestly — nothing unverified is called "supported"):**

| Platform | Status |
| --- | --- |
| QEMU (AArch64, incl. AAVMF EFI) | **Verified** — CI boots both images on every `main` push |
| VMware Fusion (Apple Silicon) / VirtualBox 7+ (Apple Silicon) | Disk formats and import templates provided (`.vmdk` + `.vmx` / `.ovf`); kernel support for commodity-hypervisor devices is on the roadmap — first measured blocker: the boot loader's fw_cfg probe aborts on firmware without that device ([#69](https://github.com/miuiadmin/BerryOS/issues/69), reproduced with a Parallels ARM64 EFI VM) |
| VMware / VirtualBox (x86_64 hosts) | Requires the full x86_64 port (today x86_64 is a minimal kernel boot port) — roadmap |

`tools/export_vm_images.sh` performs the format export (zero semantic drift — converting back to raw is byte-identical; its selftest is wired into `just test-host`). Export any local image with `just export-vm-images out/berryos-cli.img`.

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
