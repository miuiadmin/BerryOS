#!/bin/bash
# tools/hetero 的自检（berryos-33，2026-12-05）：符号翻译的纯逻辑、限速算术与参数解析的边界、
# 插件编得出来且导出入口。用法：tools/hetero/selftest.sh [--plugin]
#   缺省：qemu-plugin.h 不在时跳过编译腿（打印一行、不算红）；--plugin：不在也算红。
set -u
export LC_ALL=C
D=$(cd "$(dirname "$0")" && pwd)
FAIL=0
python3 "${D}/symbols.py" --selftest || FAIL=1
TMP=$(mktemp -d)
trap 'rm -rf "${TMP}"' EXIT
CC=${CC:-clang}
"${CC}" -O2 -Wall -Wextra -o "${TMP}/hetero_math_test" "${D}/hetero_math_test.c" || FAIL=1
[ -x "${TMP}/hetero_math_test" ] && "${TMP}/hetero_math_test" || FAIL=1
HDR=${QEMU_PLUGIN_INC:-${HOMEBREW_PREFIX:-/opt/homebrew}/include}/qemu-plugin.h
if [ -f "${HDR}" ]; then
  if bash "${D}/build.sh" "${TMP}/hetero-throttle.dylib"; then
    nm -gU "${TMP}/hetero-throttle.dylib" | command grep -q -E ' _qemu_plugin_install$' || { echo "FAIL 插件没导出 qemu_plugin_install"; FAIL=1; }
    nm -gU "${TMP}/hetero-throttle.dylib" | command grep -q -E ' _qemu_plugin_version$' || { echo "FAIL 插件没导出 qemu_plugin_version"; FAIL=1; }
  else
    FAIL=1
  fi
else
  if [ "${1:-}" = "--plugin" ]; then
    echo "FAIL 找不到 ${HDR}"
    FAIL=1
  else
    echo "跳过编译腿（找不到 ${HDR}）"
  fi
fi
[ "${FAIL}" -eq 0 ] && echo "tools/hetero selftest ok"
exit "${FAIL}"
