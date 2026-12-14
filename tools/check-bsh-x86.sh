#!/usr/bin/env bash
# Non-shipping artifact gate: do not start a Linux shell or modify either VM image.
set -euo pipefail
cd "$(dirname "$0")/.."
work=$(mktemp -d "${TMPDIR:-/tmp}/berry-bsh-cross.XXXXXXXX")
trap 'rm -rf -- "$work"' EXIT
export CARGO_TARGET_DIR="$work/target"
t=x86_64-unknown-linux-musl
objdump="$(rustc --print sysroot)/lib/rustlib/$(rustc --print host-tuple)/bin/llvm-objdump"
if [[ ! -x "$objdump" ]]; then
    echo 'install llvm-tools-preview with rustup component add llvm-tools-preview' >&2
    exit 1
fi
lib=$(rustc --print target-libdir --target "$t")/self-contained
# Keep paths containing spaces intact; no host linker or Linux crt objects.
flags=(-C linker=rust-lld -C relocation-model=static -C link-self-contained=no
       -L "native=$lib" -C "link-arg=-Map=$work/bsh.map")
export CARGO_ENCODED_RUSTFLAGS
CARGO_ENCODED_RUSTFLAGS=$(IFS=$'\x1f'; echo "${flags[*]}")
# Full LTO folds away the editor against the unsupported syscall backend.
# Verify that the command loop and lexer themselves link, not just the CRT.
CARGO_PROFILE_RELEASE_LTO=thin cargo build --bin bsh --release --locked --manifest-path user/bins/bsh/Cargo.toml --target "$t"
rustc --edition=2021 --crate-name berry_loader --crate-type rlib user/berry-loader/src/lib.rs \
    -o "$work/libberry_loader.rlib"
rustc --edition=2021 --extern berry_loader="$work/libberry_loader.rlib" \
    user/bins/bsh/check-x86.rs -o "$work/check-x86"
rustc --edition=2021 --test --extern berry_loader="$work/libberry_loader.rlib" \
    user/bins/bsh/check-x86.rs -o "$work/check-x86-tests"
"$work/check-x86-tests"
"$work/check-x86" "$CARGO_TARGET_DIR/$t/release/bsh" "$work/bsh.map" "$objdump"
mv "$work/bsh.map" "$work/default.map"
# Explicit second build, never installed. The default check above still rejects
# every syscall. The opt-in build must contain exactly the audited exit stub.
CARGO_PROFILE_RELEASE_LTO=thin cargo build --bin bsh --release --locked --manifest-path user/bins/bsh/Cargo.toml \
    --target "$t" --features berry-sys/x86-guest-exit
"$work/check-x86" "$CARGO_TARGET_DIR/$t/release/bsh" "$work/bsh.map" "$objdump" --guest-exit
