#!/usr/bin/env bash
# Non-shipping artifact gate: do not start a Linux shell or modify either VM image.
set -euo pipefail
if [[ $# != 0 && ( $# != 4 || ( ${1:-} != --boot && ${1:-} != --interactive && ${1:-} != --sessions && ${1:-} != --exec && ${1:-} != --multiapp ) ) ]]; then
    echo 'usage: check-bsh-x86.sh [--boot CODE VARS LOG_DIR | --interactive CODE VARS LOG_DIR | --sessions CODE VARS LOG_DIR | --exec CODE VARS LOG_DIR | --multiapp CODE VARS LOG_DIR]' >&2
    exit 2
fi
cd "$(dirname "$0")/.."
work=$(mktemp -d "${TMPDIR:-/tmp}/berry-bsh-cross.XXXXXXXX")
trap 'rm -rf -- "$work"' EXIT
work=$(cd "$work" && pwd -P)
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
       -L "native=$lib")
unset CARGO_ENCODED_RUSTFLAGS
build_user() {
    local variant=$1
    shift
    local args=("${flags[@]}" -C "link-arg=-Map=$work/$variant.map")
    # Full LTO folds away the editor against the unsupported syscall backend.
    # Verify that the command loop and lexer themselves link, not just the CRT.
    CARGO_ENCODED_RUSTFLAGS=$(IFS=$'\x1f'; echo "${args[*]}") CARGO_PROFILE_RELEASE_LTO=thin \
        cargo build --bin bsh --release --locked --manifest-path user/bins/bsh/Cargo.toml --target "$t" "$@"
    cp "$CARGO_TARGET_DIR/$t/release/bsh" "$work/$variant.elf"
}
if [[ ${1:-} == --interactive || ${1:-} == --sessions ]]; then
    build_user input --features berry-libc/x86-guest-input
elif [[ ${1:-} == --exec || ${1:-} == --multiapp ]]; then
    # Window-swap spawn: bsh gets the blocking stub and the dispatch feature.
    build_user exec --features berry-libc/x86-guest-input \
        --features berry-sys/x86-guest-spawn --features x86-guest-exec
else
    build_user default
fi
rustc --edition=2021 --crate-name berry_loader --crate-type rlib user/berry-loader/src/lib.rs \
    -o "$work/libberry_loader.rlib"
rustc --edition=2021 --extern berry_loader="$work/libberry_loader.rlib" \
    user/bins/bsh/check-x86.rs -o "$work/check-x86"
rustc --edition=2021 --test --extern berry_loader="$work/libberry_loader.rlib" \
    user/bins/bsh/check-x86.rs -o "$work/check-x86-tests"
"$work/check-x86-tests"
if [[ ${1:-} == --interactive || ${1:-} == --sessions ]]; then
    "$work/check-x86" "$work/input.elf" "$work/input.map" "$objdump" --guest-input
elif [[ ${1:-} == --exec || ${1:-} == --multiapp ]]; then
    "$work/check-x86" "$work/exec.elf" "$work/exec.map" "$objdump" --guest-exec
else
    "$work/check-x86" "$work/default.elf" "$work/default.map" "$objdump"
    # The default rejects all syscalls. Audit each opt-in stub set separately.
    build_user exit --features berry-sys/x86-guest-exit
    "$work/check-x86" "$work/exit.elf" "$work/exit.map" "$objdump" --guest-exit
    build_user stdio --features berry-libc/x86-guest-stdio
    "$work/check-x86" "$work/stdio.elf" "$work/stdio.map" "$objdump" --guest-stdio
fi

build_kernel() {
    local feature=$1 variant=$2
    (cd arch/x86_64 && BERRY_X86_BSH_ELF="$work/$variant.elf" BERRY_X86_BSH_MAP="$work/$variant.map" \
        cargo build --locked --offline --release --target x86_64-unknown-none --features "$feature")
    # Cargo reuses the same binary path across feature sets.
    cp "$CARGO_TARGET_DIR/x86_64-unknown-none/release/berry-x86" "$work/$feature.kernel"
}

if [[ $# == 4 ]]; then
    # Tie both invocations to this capture without treating a local hash as a signature.
    if [[ -e "$4" || -L "$4" ]]; then echo 'LOG_DIR must be new' >&2; exit 2; fi
    BERRY_BSH_COMMIT=$(git rev-parse HEAD)
    BERRY_BSH_CAPTURE=$(python3 -c 'import secrets; print(secrets.token_hex(32))')
    export BERRY_BSH_COMMIT BERRY_BSH_CAPTURE
    if [[ $1 == --sessions ]]; then
        build_kernel bsh-session input
    elif [[ $1 == --interactive ]]; then
        # Replay terminal controls on a host buffer before the real OVMF boot.
        rustc --edition=2021 --crate-name berry_confont --crate-type rlib \
            user/berry-confont/src/lib.rs -o "$work/libberry_confont.rlib"
        rustc --edition=2021 --test arch/x86_64/src/efi_window.rs \
            --extern berry_confont="$work/libberry_confont.rlib" -o "$work/efi-window-test"
        "$work/efi-window-test"
        build_kernel bsh-input input
    elif [[ $1 == --exec || $1 == --multiapp ]]; then
        # Archive-manifest children: each links at its own image base (8+8i MiB)
        # so the window-swap run and the execution trace attribute programs. The
        # kernel embeds no child metadata; the smokes write etc/x86-exec.manifest
        # from these maps (tools/x86-exec-manifest.py) into the archive.
        for i in 0 1 2; do
            name=$(echo 'xhello xtrue xcount' | cut -d' ' -f$((i+1)))
            base=$(( 0x800000 + i * 0x800000 ))
            xflags=("${flags[@]}" -C link-arg=--image-base=$base -C "link-arg=-Map=$work/$name.map")
            CARGO_ENCODED_RUSTFLAGS=$(IFS=$'\x1f'; echo "${xflags[*]}") \
                cargo build --bin "$name" --release --locked --manifest-path "user/bins/$name/Cargo.toml" \
                --target "$t" --features berry-libc/x86-guest-stdio
            cp "$CARGO_TARGET_DIR/$t/release/$name" "$work/$name.elf"
        done
        BERRY_X86_BSH_ELF="$work/exec.elf" BERRY_X86_BSH_MAP="$work/exec.map" \
            build_kernel bsh-input,bsh-exec exec
    else
        build_kernel bsh-start exit
        build_kernel bsh-stdio stdio
        build_kernel bsh-output stdio
    fi
    cargo build --locked --offline --release --manifest-path bootloader/berrydump/Cargo.toml \
        --target x86_64-unknown-uefi --features bsh-start --bin berrydump-x86
    efi="$CARGO_TARGET_DIR/x86_64-unknown-uefi/release/berrydump-x86.efi"
    if [[ $1 == --sessions ]]; then
        python3 tools/smoke-bsh-session.py "$2" "$3" "$4" "$work/input.elf" "$work/bsh-session.kernel" \
            "$efi" "$work/input.map"
        exit 0
    fi
    if [[ $1 == --exec ]]; then
        python3 tools/smoke-bsh-exec.py "$2" "$3" "$4" "$work/exec.elf" "$work/bsh-input,bsh-exec.kernel" \
            "$efi" "$work/exec.map" "$work/xhello.map" "$work/xtrue.elf" "$work/xcount.elf"
        exit 0
    fi
    if [[ $1 == --multiapp ]]; then
        python3 tools/test-x86-multiapp.py "$2" "$3" "$4" "$work/exec.elf" \
            "$work/bsh-input,bsh-exec.kernel" "$efi" "$work/exec.map" \
            "$work/xhello.elf" "$work/xhello.map" "$work/xtrue.elf" "$work/xtrue.map" \
            "$work/xcount.elf" "$work/xcount.map"
        exit 0
    fi
    if [[ $1 == --interactive ]]; then
        python3 tools/smoke-bsh-input.py "$2" "$3" "$4" "$work/input.elf" "$work/bsh-input.kernel" \
            "$efi" "$work/input.map"
        exit 0
    fi
    python3 tools/smoke-bsh-start.py "$2" "$3" "$4" "$work/exit.elf" "$work/bsh-start.kernel" \
        "$efi" "$work/exit.map"
    python3 tools/smoke-bsh-start.py "$2" "$3" "$4" "$work/stdio.elf" "$work/bsh-stdio.kernel" \
        "$efi" "$work/stdio.map" "$work/bsh-output.kernel"
fi
