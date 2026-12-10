#!/bin/bash
# 编限速插件（berryos-33，2026-12-05）：tools/hetero/build.sh <输出的动态库路径>
# 头文件随 Homebrew 的 qemu 包安装（接口第 6 版）；别处的 qemu 用 QEMU_PLUGIN_INC 指到放
# qemu-plugin.h 的目录、GLIB_INC 指到 glib 的两个包含目录（冒号分开）。
set -u
export LC_ALL=C
D=$(cd "$(dirname "$0")" && pwd)
OUT=${1:?用法：tools/hetero/build.sh <输出的动态库路径>}
PREFIX=${HOMEBREW_PREFIX:-/opt/homebrew}
CC=${CC:-clang}
mkdir -p "$(dirname "$OUT")"
"${CC}" -O2 -Wall -Wextra -shared -fPIC -fvisibility=hidden \
  -I"${QEMU_PLUGIN_INC:-$PREFIX/include}" \
  -I"${GLIB_INC:-$PREFIX/include/glib-2.0}" -I"${GLIB_LIB_INC:-$PREFIX/lib/glib-2.0/include}" \
  -Wl,-undefined,dynamic_lookup -o "$OUT" "$D/hetero-throttle.c"
