#!/usr/bin/env bash
# Guest-app compile gate: every user/bins crate must compile for the target it ships on.
#   - no_std 组：user 工作区 members 里的 bins/*（目标 aarch64-unknown-none，来自根
#     .cargo/config.toml 的 build.target）——对 user 工作区一次 `cargo check`；
#   - musl-std 组：user/bins 下其余带 Cargo.toml 的 crate——逐 crate
#     `cargo check --target aarch64-unknown-linux-musl`。
# 来由：`Insets` 加 `hinge` 字段时 7 个 guest 应用在 musl 目标上 E0063 而无人察觉——
# host 下游清单从不编 guest 目标。本门只做编译检查，不产出镜像、不启动 VM；
# target 目录放临时目录，退出即清。svcmgr 的 build script 依赖 `just build-user`
# 产出的 userbins/app/*.bap，缺则跳过并打印原因。
# 不在任何发布流里的 crate 显式豁免（Justfile「GUI-8 视觉补全退役」：appstub 的 ELF
# 构建面已退役、仅存占位 fallback 职能，不是 user 工作区成员，也不进 musl rootfs）。
set -euo pipefail
cd "$(dirname "$0")/.."
work=$(mktemp -d "${TMPDIR:-/tmp}/berry-guest-check.XXXXXXXX")
trap 'rm -rf -- "$work"' EXIT
export CARGO_TARGET_DIR="$work/target" CARGO_NET_OFFLINE=true CARGO_INCREMENTAL=0
musl=aarch64-unknown-linux-musl
retired=' appstub '
# 空格分隔（成员判断用 " $none " == *" $name "*，换行分隔会漏判）。
none=$(sed -n '/^members *= *\[/,/\]/p' user/Cargo.toml | grep -oE '"bins/[a-z0-9-]+"' | tr -d '"' | sed 's#^bins/##' | tr '\n' ' ')
pkgs=()
skipped=()
for b in $none; do
    if [[ $b == svcmgr ]] && ! compgen -G 'userbins/app/*.bap' >/dev/null; then
        skipped+=("$b(needs userbins/app/*.bap from just build-user)")
        continue
    fi
    pkgs+=(-p "$b")
done
echo "== no_std 组（aarch64-unknown-none）: ${pkgs[*]}"
if ! out=$(cargo check --locked --manifest-path user/Cargo.toml "${pkgs[@]}" 2>&1); then
    echo "FAIL no_std 组"; echo "$out" | grep -E '^error' -A6 | head -40
    fails=1
else
    echo "ok   no_std 组"
fi
echo "== musl-std 组（${musl}）"
for m in user/bins/*/Cargo.toml; do
    name=$(basename "$(dirname "$m")")
    if [[ " $none " == *" $name "* ]]; then continue; fi
    if [[ $retired == *" $name "* ]]; then
        skipped+=("$name(ELF 构建面已退役——Justfile GUI-8 视觉补全)")
        continue
    fi
    if out=$(cargo check --locked --manifest-path "$m" --target "$musl" 2>&1); then
        echo "ok   $name"
    else
        echo "FAIL $name"; echo "$out" | grep -E '^error' -A6 | head -24
        fails=1
    fi
done
for s in "${skipped[@]:-}"; do [[ -n $s ]] && echo "SKIP $s"; done
if [[ ${fails:-0} != 0 ]]; then
    echo "check-guest-apps: FAIL（见上）" >&2
    exit 1
fi
echo "check-guest-apps: all guest apps compile"
