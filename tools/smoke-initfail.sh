#!/usr/bin/env bash
# smoke-initfail.sh —— init 注入相：把一个非关键服务的 ELF 弄坏，断言 shell 仍达
# 且降级行点名（punch P1·init 注入腿；沿 B4 掉电相的故障注入先例）。
#
# 注入 = 造毒卷：含该条目的 rootfs 分卷里，把条目数据头 4 字节（ELF 魔数）清零
# （tools/cpio_poison.py——分卷是一份连续归档按 32MiB 切开的字节段，条目可以
# 跨卷，所以它按连续流定位、只改写命中的那一卷）。svcmgr 对拉不起来的服务打
# 一行可见降级「eco: <服务> spawn」后继续；条目不在卷里则它根本不试（cpio_find
# 无命中即跳过，不打降级行）——所以要「原位弄坏」而不是「删掉」。
#
# 首次取证（2026-11-24，bin/berry-thermal）：毒卷启动后串口第 84 行
# 「eco: thermal spawn」、第 259 行「BSH ok」、第 277 行「INPUT ok」。2026-11-30 起本相带
# `noktest`（生产形），bsh 不再跑启动自验链、不打「BSH ok」——到齐判据改认 bsh 提示符。
#
# 拓扑 = 内核 + rootfs 分卷（毒卷）+ noktest + virtio-tablet，无 netdev 无盘
# （B4 三 boot 同款「无 netdev」先例；无盘 = fsmgr 走 RAM-only 降级，bsh 照起；
# 无 framebuffer 是本拓扑的常态，串口里会有「eco: fb absent」，不是注入的）。
#
#   SMOKE_INITFAIL=<cpio 条目>=<降级词> bash tools/smoke-initfail.sh
#     缺省 bin/berry-thermal=thermal spawn。smoke.sh 在 SMOKE_INITFAIL 在场时于
#     末尾调用本件；也可单跑（验证本相不必走完前七相）。不带宿主端口，不拿
#     smoke 锁。退出：0 到齐 / 1 红。SMOKE_KEEP_LOG=1 保留串口日志。
set -u
export LC_ALL=C # 语区钉（2026-12-05，markers.sh 自检机查）：BSD grep/tr 在 UTF-8 语区遇串口非法字节会漏判标记或截断摘录——按字节判。
SCRIPT_DIR=$(cd "$(dirname "$0")" && pwd)
cd "$SCRIPT_DIR/.."
source "$SCRIPT_DIR/paths.sh"
KERNEL=$(berryos_kernel debug)

QEMU=${QEMU:-qemu-system-aarch64}
SPEC=${SMOKE_INITFAIL:-bin/berry-thermal=thermal spawn}
DEADLINE_INITFAIL=${DEADLINE_INITFAIL:-300}
LOG=""
QEMU_PID=""
POISOND=""

fail() {
  echo "smoke-initfail: FAIL: $1" >&2
  if [ -n "$LOG" ] && [ -f "$LOG" ]; then
    echo "---- 串口日志尾部（${LOG}）----" >&2
    tail -30 "$LOG" >&2
  fi
  exit 1
}
cleanup() {
  [ -n "$QEMU_PID" ] && kill "$QEMU_PID" 2>/dev/null
  [ -n "$POISOND" ] && rm -rf "$POISOND"
  if [ -n "$LOG" ] && [ -z "${SMOKE_KEEP_LOG:-}" ]; then rm -f "$LOG"; fi
}
trap cleanup EXIT

command -v "$QEMU" >/dev/null 2>&1 || fail "找不到 ${QEMU}"
[ -f "$KERNEL" ] || fail "内核未构建（先 just build）：${KERNEL}"
case "$SPEC" in
  *=*) ;;
  *) fail "SMOKE_INITFAIL 形如 <cpio 条目>=<降级词>，实得「${SPEC}」" ;;
esac
ENTRY=${SPEC%%=*}
WHY=${SPEC#*=}
[ -f rootfs.cpio ] || fail "缺 rootfs.cpio（build-user 应产出）"

# 造毒卷。cpio_poison 三态：0 出毒卷（stdout 一行 = 被改写的卷的文件名）/
# 3 没有这个条目 / 2 读不出。分卷在席走多卷名，缺席回落单卷（smoke.sh 同款）。
POISOND=$(mktemp -d "${TMPDIR:-/tmp}/berryos-initfail.XXXXXX")
LOG=$(mktemp "${TMPDIR:-/tmp}/berryos-initfail-log.XXXXXX")
VOLS=()
vi=0
while [ -f "rootfs${vi}.cpio" ]; do VOLS+=("rootfs${vi}.cpio"); vi=$((vi+1)); done
[ "${#VOLS[@]}" -gt 0 ] || VOLS=(rootfs.cpio)
POISONED=$(python3 tools/cpio_poison.py --entry "$ENTRY" --out-dir "$POISOND" "${VOLS[@]}") || {
  rc=$?
  [ "$rc" -eq 3 ] && fail "条目 ${ENTRY} 不在任何 rootfs 卷里——svcmgr 对缺条目不打降级行，本相无从注入"
  fail "造毒卷失败（cpio_poison rc=${rc}）"
}
FWCFG=""
if [ "${VOLS[0]}" = rootfs.cpio ]; then
  FWCFG="-fw_cfg name=opt/berry/rootfs,file=${POISOND}/rootfs.cpio"
else
  i=0
  while [ "$i" -lt "${#VOLS[@]}" ]; do
    f="${VOLS[$i]}"
    [ "$f" = "$POISONED" ] && f="${POISOND}/${f}"
    FWCFG="${FWCFG} -fw_cfg name=opt/berry/rootfs${i},file=${f}"
    i=$((i+1))
  done
fi

echo "smoke: QEMU 启动（init 注入相：${ENTRY} 的 ELF 魔数清零〔毒卷 ${POISONED}〕，无 netdev 无盘）"
"$QEMU" -machine virt -cpu cortex-a72 -m "${SMOKE_MEM:-128M}" -nographic -kernel "$KERNEL" \
  $FWCFG \
  -fw_cfg name=opt/berry/noktest,string=1 \
  -global virtio-mmio.force-legacy=false \
  -device virtio-tablet-device,id=tab0 \
  < /dev/null > "$LOG" 2>&1 &
QEMU_PID=$!
t0=$(date +%s)
while :; do
  kill -0 "$QEMU_PID" 2>/dev/null || fail "QEMU 提前退出"
  if grep -aqF "eco: ${WHY}" "$LOG" && grep -aqF 'bsh> ' "$LOG"; then break; fi
  [ $(( $(date +%s) - t0 )) -gt "$DEADLINE_INITFAIL" ] \
    && fail "init 注入相 ${DEADLINE_INITFAIL}s 未到齐——降级行「eco: ${WHY}」与 bsh 提示符「bsh> 」须都在"
  sleep 1
done

# 到齐后的三条反假绿：降级行恰一次；服务没有其实起来；rootfs 交付没被毒卷弄断。
n=$(grep -acF "eco: ${WHY}" "$LOG")
[ "$n" -eq 1 ] || fail "降级行「eco: ${WHY}」出现 ${n} 次（期望恰 1）"
SVC=${ENTRY##*/}
! grep -aqF "eco: ${SVC} up" "$LOG" \
  || fail "降级行在，但「eco: ${SVC} up」也在——服务其实起来了，注入没生效"
! grep -aqF 'ROOTFS vmo=none' "$LOG" \
  || fail "ROOTFS vmo=none（rootfs VMO 交付缺席——毒卷把入机侧也弄断了）"
kill "$QEMU_PID" 2>/dev/null
wait "$QEMU_PID" 2>/dev/null
QEMU_PID=""
echo "smoke: init 注入相到齐（${ENTRY} 拉起失败 → 「eco: ${WHY}」点名，shell 仍达〔bsh> 提示符〕）"
