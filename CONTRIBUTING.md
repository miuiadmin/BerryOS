# Contributing to BerryOS

BerryOS is developed in this repository. Start a branch from `main` (or use a fork), then [open a pull request](https://github.com/miuiadmin/BerryOS/compare) targeting `miuiadmin/BerryOS:main`. Code, tests, and product documentation are reviewed and merged here. No access to another repository is needed.

## Build and test locally

Install Git, `just`, QEMU 10 or newer (`qemu-system-aarch64`), Python 3.11 or newer, and Rust at the version in [`rust-toolchain.toml`](rust-toolchain.toml). `just test-host` also needs `cargo-nextest`. On macOS the recipes prefer Homebrew's Bash 5 over the stock Bash 3.2. The [README](README.md) has the quick start.

```sh
rustup target add aarch64-unknown-none aarch64-unknown-linux-musl x86_64-unknown-none
just build                       # produces the inputs used by the host tests
SMOKE_PHASES=boot just smoke     # ARM64 boot and serial-console assertions
just test-host                   # host unit tests and repository checks
```

## Pull requests

Keep a PR focused. Say what changes for a user, and include the command and result that verify it. Add a regression test for behaviour changes where practical. Follow `rustfmt`, explain the invariant for new `unsafe`, and include only material you have the right to publish. Contributions are licensed under [Apache-2.0](LICENSE).

`main` is protected. Update your branch with the current `main`, resolve review discussions, and wait for these four required GitHub Actions checks:

| Required check | What it runs |
| --- | --- |
| `ARM64 · build + boot smoke` | ARM64 build, QEMU boot assertions and launch variants, and a release-mode link check |
| `x86_64 · build + boot smoke` | Build and boot of the minimal x86_64 port |
| `Dependency policy` | Workspace dependency license and advisory checks |
| `just test-host (ubuntu-24.04)` | A clean build followed by the host-side tests |

The [CI](.github/workflows/public-ci.yml) and [host-test](.github/workflows/host-tests.yml) workflows run on GitHub-hosted Ubuntu for pull requests and pushes to `main`. The boot jobs upload the serial logs they collect; look under the run's **Artifacts** when diagnosing a boot failure.

## Getting the image for a merged change

**A merged version bump or a green image build is not publication.** To check one commit against GitHub, run `python3 -B tools/beta_status.py --revision "$MERGED_COMMIT" --require-public` with `gh` configured. It reports `UNTAGGED`, `TAG_ONLY`, `DRAFT` (when visible), `OTHER_COMMIT`, or `PUBLIC_METADATA`. Only the last state passes `--require-public`: the public prerelease, exact tag commit, versioned catalog metadata, downloaded build record and successful tag run must agree. This does not verify disk bytes or the live website. Without `--require-public`, pending states are informational; lookup failures remain errors.

Open the [image workflow](https://github.com/miuiadmin/BerryOS/actions/workflows/release.yml) and select the successful **push to `main`** run for the actual merged commit, not the PR head. Download the workflow artifacts `berryos-image`, `berryos-shell-vm`, `berryos-x86-shell-preview`, `berryos-x86-headless` and `berryos-x86-desktop`; the separate diagnostic `berryos-x86-vm` remains a bring-up artifact. The five closure bundles contain the ARM64 desktop/shell and x86 shell-preview/headless/desktop raw IMG files, sidecar evidence and a shared `build-record.json`. Hypervisor containers are optional local conversions, not release images. After extracting a zip, run `sha256sum -c SHA256SUMS.txt` (or `shasum -a 256 -c SHA256SUMS.txt` on macOS). Compare the `commit` and `run_id` in every `build-record.json` with the selected run. The record also gives the workspace `version`, source repository, event, and ref; a tagged build must match `v` plus the workspace version.

The x86_64 CI job boots `just image-berrydump-x86` in OVMF, then rebuilds it with a fresh Cargo target directory and compares the complete raw disks byte for byte. Only the final diagnostic EFI link uses a fixed PE timestamp. This checks repeatability on the pinned runner, not identical output across toolchains. Build records still identify separate runs; the diagnostic disk is not a Shell image.

For a machine check, use the full commit and run ID from GitHub Actions, not values copied from the downloaded bundle:

```sh
python3 tools/verify-image-bundle.py ./extracted-image --commit "$MERGED_COMMIT" --run-id "$RUN_ID"
```

This checks all four checksummed files and the recorded source run. Add `--require-boot-version` for the full image to also match the first boot banner. Release verification additionally uses `--require-build-identity --expected-level "$(python3 tools/bcts/abi_level.py tools/abi.toml)"`; that opt-in gate binds the first complete banner SHA12, the unique `.berryver` stamp, and each on-disk manifest row's size/SHA/platform revision. For a new raw-only Shell bundle, pass `--variant shell`; this also requires the matching boot version and same-boot serial command evidence. For flat Release downloads, add `--layout release --ref "refs/tags/$TAG" --event push`; the verifier selects the appropriate checksum table. Historical Shell bundles with additional hypervisor files retain their original checksum layout; check those with their published SHA-256 list. None of these offline checks substitutes for a new boot test or a signature.

For a complete flat Release download, additionally run `python3 -B tools/verify-release-set.py ./public-assets --tag "$TAG" --commit "$MERGED_COMMIT" --run-id "$RUN_ID"`. It checks the versioned catalog (four editions / 16 files before v0.2.1-beta.16, five / 21 for beta.16–17, five / 23 from beta.18 with the x86_64 Core data disk and bundle manifest), build-record identity, exact checksum manifests and raw asset digests. Public assets include Diagnostics, not the x86 desktop workflow bundle. The diagnostic disk layout is checked separately with `python3 tools/local_editions.py --identify "$DIR/berryos-<version>-diagnostics-x86_64.img"`; this is the FAT, VOLPROOF and PE32+ gate, not EFI execution or VM compatibility evidence.

The tag job checks the same commit again, fills missing attachments by draft ID and checks every remote size and SHA-256 digest. A conflicting file or public release stops the job; nothing is overwritten. To check the five workflow bundles (including the x86 desktop), run `python3 -B tools/beta_release.py --verify --root . --tag "$TAG" --commit "$MERGED_COMMIT" --run-id "$RUN_ID" --mainline-evidence "$MAINLINE_JSON" --publishable --output berry-beta-release.v1.json`. The resulting workflow receipt records successful same-SHA public-main CI; it does not create a tag or publish a Release. Retry the same run for interrupted uploads. Only after a successful tag run and review of the verified draft, publish it as a prerelease in the GitHub UI. This is separate from [publishing the SDK](.github/workflows/sdk-publish.yml).

The publication signal starts Download center on `main` (the only permitted Pages deployment branch). It verifies the highest supported public beta, then reads back its complete `release.json` and homepage digest. If the event is suppressed (e.g. a token-driven publication), dispatch Download center on `main` manually. A green attachment job alone is not a public deployment.

For either current AArch64 product bundle, add `--require-arch aarch64 --require-variant-stamp --require-build-identity --expected-level "$(python3 tools/bcts/abi_level.py tools/abi.toml)"` (also `--variant shell` for Shell). This reads the selected raw disk, checks the EFI, kernel and executable `bin/bsh` machine headers, checks the on-disk startup variant and rejects the four desktop programs in Shell, then binds the first complete banner SHA12, unique `.berryver`, and manifest size/SHA/platform_revision rows. For historical images without a direct-boot stamp, use the architecture check alone. These product checks do not apply to the x86_64 diagnostic disk and do not certify a hypervisor. See the [image and acceptance matrix](docs/虚拟机镜像与验收矩阵.md).

## Release notes

Each release's user-facing notes live in `releases/notes/v<version>.md` and are used directly as the GitHub Release body (`gh release create/edit --notes-file releases/notes/v<version>.md`); the public download center also renders the user-facing part (English first, Chinese second). The format is defined in `docs/版本管理标准v1.0.md` §3.2 and explained in `.agents/skills/release-notes/SKILL.md`: `# BerryOS <version> release notes` with `## Highlights` / `## New features` / `## Fixes` / `## Performance and stability` / `## Compatibility and known limitations`, then `---` and `# BerryOS <version> 发布说明` with `## 版本亮点` / `## 新功能` / `## 修复` / `## 性能与稳定性` / `## 兼容性与已知限制` (each with at least one `- ` bullet; state explicitly when there is no user-visible performance change), an optional shared `## Downloads / 下载`, and internal engineering work collapsed under `<details><summary>Internal engineering changes / 内部工程变更</summary>`. Internal process jargon — direction numbers, `train`, gates, ledgers, slices, rounds, PR numbers, commit hashes — is rejected in the user-facing part. Run `python3 -B tools/release_notes.py --check-all` (`--self-test`; `--template <version>` starts a new note) before tagging: `tools/tag_beta.py` refuses to tag when the note for that tag is missing or fails the check, and the download-center build fails when the latest tag's note is missing or invalid.

## Inspecting versions before a release

Run `python3 tools/ver_inventory.py --revision <commit>` to list committed system, platform API, Cargo package, and app manifest versions. This lists source declarations, not the packages actually included in an image. For a planned beta, pass `--expect-beta-tag <v0.x.y-beta.N>` to check the name against the committed system version. Neither operation creates tags or releases. A tagged image build checks the tag version and requires its commit to be reachable from the public `main` fetched for that run. Branch images remain available for validation before merging. For actual tagging use `python3 -B tools/tag_beta.py "$TAG" "$MERGED_COMMIT"` from a clean checkout of that exact commit. It runs both gates before creating a local, non-forced tag; pushing remains a separate maintainer action. For a read-only rehearsal, also pass `--require-mainline-jobs` to `ver_inventory.py`: it queries the GitHub API and requires the four mainline jobs (public CI `arm64`, `x86_64` and `supply-chain`, plus Host tests) to have succeeded at exactly that commit on public `main` (`tools/mainline_gate.py` runs the same gate standalone).

To review which declared versions changed between two commits, run `python3 tools/ver_inventory.py --compare-from <base> --revision <target>`. The JSON delta keeps system version and platform level separate from Cargo and app entries. Entries are matched by manifest path: additions or removals have a null `before` or `after`, and a Cargo inheritance-source change is reported even if the effective version stays the same. This does not detect code changes or establish what was shipped in an image.

After changing the system workspace version, update the packaged `uname` snapshot with `python3 tools/sync-uname-version.py --write`. Without `--write` the command only checks for drift. The snapshot lets `berry-libc` build outside this repository without reading the consuming workspace's version.

Before building, run `python3 tools/check-workspace-locks.py` (`--offline` with a warm Cargo cache). Host tests and the image workflow run this check before an unlocked build can silently refresh a stale lock. It checks every tracked manifest declaring `[workspace]`, including standalone tools and applications. Cargo resolves optional dependencies too. A lock beside a member is not a substitute for the workspace lock.

For each stale consumer, run `cargo metadata --offline --all-features --format-version 1 --manifest-path <workspace>/Cargo.toml > /dev/null` with the dependencies cached. Review and commit the affected locks with the version change, then re-run the check. Do not copy the root lock, replace versions by name, or change independently versioned packages just to match the system version.

## Security

For vulnerabilities, use the private reporting channel in [SECURITY.md](SECURITY.md), not a public issue or PR.
