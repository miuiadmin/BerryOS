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

## Choose your BerryOS edition

[**Open the download center →**](https://miuiadmin.github.io/BerryOS/) · Select the guest CPU, download an image and verify its SHA-256 in your browser. The image stays on your device.

[Download a release](https://github.com/miuiadmin/BerryOS/releases). Match the **guest CPU architecture** first, then choose an edition. These are bootable raw disks, not installer ISOs. `<version>` is the release tag without its leading `v`.

| Edition | Guest CPU | Download | Startup |
| --- | --- | --- | --- |
| **BerryOS Desktop** | ARM64 | `berryos-<version>-desktop-arm64.img` | Graphical desktop with launcher, Files and Settings |
| **BerryOS Core** | ARM64 | `berryos-<version>-core-arm64.img` | Direct `bsh>` console without GUI services |
| BerryOS Core Preview | x86_64 | `berryos-<version>-core-preview-x86_64.img` | Experimental `mini>`, not full `bsh` |
| BerryOS Core | x86_64 | `berryos-<version>-core-x86_64.img` | Pure-Shell `bsh>` product disk with optional FAT16 data disk |
| BerryOS Desktop (CI closure artifact) | x86_64 | `berryos-<version>-desktop-x86_64.img` | x86 desktop product image; runtime GUI proof remains separate |
| BerryOS Diagnostics | x86_64 | `berryos-<version>-diagnostics-x86_64.img` | EFI hardware diagnostics, not a daily-use OS |

**Download one edition** (Python 3.11+, `just`, no GitHub login):

```sh
just download desktop
just download core@arm64    # ARM64 command-line Core
just download core@x86_64   # x86_64 pure-Shell Core (same edition name, picked by architecture; bare `core` is refused as ambiguous)
just download core-preview
just download diagnostics
```

Pick one command. It downloads the image and its own verification files into `out/downloads/<image-stem>/`. The default tag matches the checkout; use `just download core v0.2.1-beta.10 out/second` to pin a release and destination. The command checks the public tag commit, successful release run, GitHub asset hashes, checksums and guest contents before publishing the folder. It prints the verified `.img` path on stdout. Existing destinations are not replaced. For beta.9 and earlier use the original release page.

**Verify downloads:** fetch every file sharing your image's stem, including its `.sha256`, plus the common `build-record.json`. In a fresh directory run `shasum -a 256 -c <stem>.sha256` or `sha256sum -c <stem>.sha256` on Linux. Keep each release in a separate directory.

**Build locally:** `just images` builds the currently published edition set into `out/editions/local/`, including `SHA256SUMS.txt`. Use `just images out/editions/second` for a fresh destination. The full matrix needs both guest toolchains. Local builds are not GitHub assets. `just export-vm-images core` (also `desktop`, `core-preview`, `diagnostics`) or `just export-vm-images <disk.img>` creates local VDI, VMDK and QCOW2 conversions in `out/vm/`; conversions are not release variants. Existing disks are never replaced. Use `just export-vm-images core '' out/second` for a different directory. Verify conversions with `qemu-img compare`; conversion does not prove boot compatibility.

**Older releases and local builds:** beta.9 and earlier retain their published names. `just image-gpt` still produces `out/gpt/berryos.img` (Desktop) and `out/gpt/berryos-shell.img` (Core). Both share the same EFI loader and kernel. The root filesystem selects startup. Build paths, CI artifact keys and `etc/berry-variant` remain internal interfaces.

The release workflow binds the exact merged commit, successful public CI run, build records and raw IMG SHA-256 values in a `berry.beta-release.v1` receipt. Run `python3 -B tools/beta_release.py --self-test` for the offline closure rehearsal. VMware and VirtualBox front-window boot/keyboard interaction remain `NOT_PROVEN`; local VDI/VMDK conversion does not add a release variant or certify either hypervisor.

### Convert the verified IMG in your browser

Open the [download center](https://miuiadmin.github.io/BerryOS/), choose the **guest** architecture, download the raw IMG and drop it into the verification box. After SHA-256 matches, save the system as VDI or a single-file VMDK. ARM64 beta.12 also offers a separate **blank** 16–2047 MiB data partition (256 MiB by default). Only create it for a fresh setup. Keep existing writable disks and back them up offline. The page does not upload the selected file. Conversion preserves the guest architecture; it is not VMware certification.

### ARM64 data capacity and offline migration (beta.12)

`just core-data new.img 256` or `just desktop-data new.img 256` creates a **new** 256 MiB FAT16 partition. Choose any whole number from 16 through 2047 MiB (default 16); the disk adds 1 MiB before the partition, for at most 2 GiB total. Use the matching beta.12 system image. Existing beta.11 profiles still work unchanged. This does not increase the guest single-file or root-directory limits.

To copy a beta.11 profile, shut down and back up the **actual writable disk**. For a standalone VDI, export a raw copy using `qemu-img convert -f vdi -O raw data.vdi backup.img` with an unused destination. If already raw, use the offline data IMG as the source. Never use the system IMG. In a checkout of this tag:

```sh
python3 tools/migrate_profile.py core backup.img larger.img --size-mib 256
just export-vm-images larger.img larger ./new-volume
```

Use `desktop` instead of `core` for Desktop. Migration reads only 16 MiB beta.11 profiles and checks the newly copied files before publishing. Only regular uppercase short-name root files are supported. Subdirectories, long names, ambiguous entries and invalid chains stop migration. Use fresh output; never resize in place. Retain the backup until a cold boot with the new data disk on port 1 verifies your files.

### Native SATA data disk · ARM64 (from v0.2.1-beta.11)

Use the same raw image as QEMU, not a hypervisor-specific OS. Tested layout: VirtualBox 7.2.22 on Apple Silicon, Other_arm64, EFI, one CPU, 2048 MiB, VMSVGA 32 MiB, xHCI USB keyboard and USB Tablet, no NIC or serial, Intel AHCI with two ports. Only the measured high-MMIO PCI layout is supported. With `just`, Python 3.11+ and `qemu-img`, use a **new directory** for the pair:

```sh
image=$(just download core)   # for Desktop use desktop and desktop-data instead
pair="$HOME/BerryOS/Core-SATA"   # use a different directory for Desktop
mkdir -p "$HOME/BerryOS" && mkdir "$pair" &&
  just core-data "$pair/data.img" &&
  just export-vm-images "$image" system "$pair" &&
  just export-vm-images "$pair/data.img" data-volume "$pair"
```

Attach `system.vdi` to port **0** and `data-volume.vdi` to **1**. This is a one-time conversion. Reuse and back up the writable **VDI** while powered off, not the original empty IMG. Never hot-swap. Core: check `df` shows 16334 KiB and use uppercase root names such as `NOTE.TXT`. Desktop: change language or theme on Settings page 3, return Home, wait and restart. Missing or rejected disks can leave you in RAM-only mode. This example uses the default 16 MiB FAT16 profile, not a writable OS partition, general SATA driver, physical hardware or VMware certification.

### Desktop · Persistent preferences (ARM64 / QEMU virt)

Use QEMU with a graphical display backend, AAVMF and Python 3.11+. The original Desktop image boots with a temporary overlay. Use a separate profile for settings and layout, outside the build tree:

```sh
image=$(just download desktop)  # or set image to your existing Desktop IMG
profile="$HOME/BerryOS/Desktop/data.img"
just desktop-data "$profile"   # first time only; never overwrites a disk
just run-desktop "$image" "$profile"
```

Open Settings, page 3. Change the theme or language, return Home, wait for writes to finish and exit QEMU. Run the last command again. Back up the profile (17 MiB by default) while stopped. Core and Desktop disks have separate identities. `just smoke-desktop-data "$image"` uses new test disks and checks the FAT files and visible state through four cold boots (A/A/B/A). This verifies preferences, not arbitrary app data, power-loss recovery or SATA persistence on other hypervisors.

### Core · Persistent data disk (ARM64 / QEMU virt)

With Python 3.11+, QEMU and AAVMF installed, run from the checkout:

```sh
image=$(just download core)    # or set image to an existing ARM64 Core IMG
just core-data                 # once; never overwrites an existing out/core-data.img
just run-core "$image"         # reuse this command and disk on subsequent boots
```

At `bsh>`, use `df` to check `/dev/root` has 16334 KiB, then `run echo hello > NOTE.TXT`. Wait for the prompt, press Ctrl+A then lowercase x, relaunch and `cat NOTE.TXT`. Use uppercase 8.3 names in the root directory; lowercase names may stay in RAM. By default the separate 17 MiB disk has a 16 MiB FAT16 partition. Back it up while stopped. To keep it outside the build tree, pass the same custom path (e.g. `~/BerryOS/Core/data.img`) to `just core-data` and as the second argument to `just run-core`.

The OS disk uses a temporary snapshot. `just smoke-core-data "$image"` tests six cold boots on a new disposable data disk, not your personal one. This path uses VirtIO-MMIO; no claim for VirtualBox SATA, VMware, Desktop or power loss recovery.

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
