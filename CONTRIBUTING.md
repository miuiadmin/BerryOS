# Contributing to BerryOS

This repository is a whitelisted mirror of the main development repository (see [docs/MIRROR.md](docs/MIRROR.md)). Changes land upstream first and are exported here; pull requests opened here are reviewed and carried upstream by the maintainers.

## Before you start

- Rust, with the version pinned in [`rust-toolchain.toml`](rust-toolchain.toml).
- `just`, `qemu-system-aarch64` (QEMU 10 or newer), and Python 3.11 or newer.
- On macOS, Homebrew's `bash` as well: the recipes and test scripts prefer bash 5 over the stock bash 3.2.
- `cargo-nextest`, for `just test-host` (which currently needs a macOS host — see *What CI runs*): `brew install cargo-nextest` or `cargo install cargo-nextest --locked`.

```sh
rustup target add aarch64-unknown-none aarch64-unknown-linux-musl x86_64-unknown-none
just build                      # kernel + user-space image chain
SMOKE_PHASES=boot just smoke    # unattended boot smoke: serial-console assertions on QEMU virt
just test-host                  # host-side unit tests, no QEMU boot
```

## What CI runs

Every push to `main` and every pull request runs [`.github/workflows/public-ci.yml`](.github/workflows/public-ci.yml) on GitHub-hosted runners, using the same `just` recipes as a local checkout:

| Job | What it proves |
| --- | --- |
| `ARM64 · build + boot smoke` | `just build`, the 32-marker boot smoke on QEMU `virt`, and `just build-release` (link guard) |
| `x86_64 · build + boot smoke` | the minimal x86_64 port builds and boots |
| `Dependency policy` | `cargo-deny`: licenses and advisories, for every workspace |

Two more workflows run on the same pushes. [`host-tests.yml`](.github/workflows/host-tests.yml) runs `just build` and then `just test-host` on a macOS (Apple Silicon) runner — the host platform this suite is developed on. Guest-side crates keep their `berry-libc` and MMIO code out of host builds behind `cfg(target_os = "linux")`, which only holds on a macOS host, so on Linux `just test-host` stops at those crates. `Release` builds the bootable disk image (`just image`), EFI-boot-smokes it, and attaches the verified image to the GitHub Release when a `v*` tag is pushed.

Serial-console logs are attached to every run, green or red.

## Pull requests

- Keep a pull request focused on one change.
- CI must be green.
- Follow `rustfmt`. New `unsafe` needs a comment stating the invariant it upholds.
- For a behaviour change, add or extend a test or a smoke assertion where practical.
- Contributions are licensed under [Apache-2.0](LICENSE).

## Security

Do not open public issues for security problems; see [SECURITY.md](SECURITY.md).
