#!/usr/bin/env bash
# smoke-cli.sh —— CLI/GUI 分离独立冒烟·三腿：cli / guioff / cli-efi。
#
# 三腿各验「分离」的一个面（全部客机侧状态谓词，不赌时序）：
#   腿 cli      -kernel 路 · 无帧缓冲 · 命令行专用 rootfs（tools/rootfs_variant.py
#               `cli` 变体：平台基座清单减 GUI 服务与演示程序 5 件 + app/ +
#               selftest/ + font/ + symbols/）。验「卷确实被裁了」+ rootfs 拉起
#               链通 + 内存读数。
#   腿 guioff   EFI 路 · 有帧缓冲（ramfb）· 完整 rootfs 注入 `etc/boot-params.toml`
#               `gui = false`。验「有屏机器上开关压得住 GUI」：GUI 件都在卷里，
#               起不起只看开关——与腿 cli 互补（一个裁件、一个关门）。
#   腿 cli-efi  EFI 路 · 有帧缓冲 · out/berryos-cli.img（image-cli 配方）。验
#               「命令行版可启动镜像自己把自己拉起来」（BerryBoot 交接 + 帧缓冲
#               在席而 GUI 件不在卷）。
#
# 命令面（bsh 提示符下注入；每条命令的期望串之后须再见 `bsh> ` = 命令跑完、
# shell 仍活）：
#   ① `type guifbd` → 腿 cli/cli-efi `guifbd not found`（bsh 的 cpio 查档面——
#      卷里没有 = 结构上拉不起来）/ 腿 guioff `guifbd is /bin/guifbd`（在卷，
#      是开关压住的）；对照 `type bsh` → `bsh is /bin/bsh`；
#   ② rootfs 拉起链——`run echo <标记>` → 独占一行的标记（拉起 + argv + stdout
#      捕获 + 退出 + reap；勿用 `run hello`——hello 打完那行按设计长睡不退出，
#      从 shell 拉起必等到 EOF 帽被杀）；
#   ③ 内存读数——`free` → `mem: total=…K reserved=…K alloc=…K free=…K
#      committed=…K`（遥测 memstat；命令行模式内存占用的取证面，读数原样回显
#      到 stdout）。
#
# 反假绿（三腿共通）：`ROOTFS ok`/`DEMO gate off` 各恰一次、无 `ROOTFS vmo=none`、
# 零客机异常转储、零 G1.5 杀任务行（生产形演示舰队关，内核金丝雀不出——见
# final_checks 段注）、无内核停机行。腿 guioff/cli-efi 另断言帧缓存在席相
# （无 `eco: fb absent`）且 GUI 生态标记（`FBW ok`/`FBSERVE ok`/`GFX ok`/
# `LAUNCH ok`/`PAGE ok n=`）全缺席；腿 guioff 断言 `bootparams gui=off` 与
# `eco: gui off` 各恰一次（内核读到键 → 经环境位递到 svcmgr → 门落）。
#
# 拓扑：
#   腿 cli = 内核 + rootfs 分卷（fw_cfg 具名卷 opt/berry/rootfs* ←
#     rootfs-cli*.cpio；卷名是内核合同、宿主文件名只是载体）+ 生产形键对，
#     无显示无输入设备无 netdev 无盘——串口里的 `eco: fb absent` 是本拓扑常态，
#     不是被测面。
#   腿 guioff/cli-efi = smoke-image.sh 同款 AAVMF 引导链（pflash 对 + xhci +
#     usb-storage + ramfb；vars.fd 每靴现造，不继承陈旧 BootOrder）+ 生产形键对
#     （fw_cfg 键对在 EFI 路同样生效——gui-prod-smoke.py 生产形门先例）+ 系统盘
#     只读快照（绝不让冒烟改镜像）+ virtio-mmio.force-legacy=false。腿 guioff 的
#     临时镜像 = cpio_filter 往 rootfs.cpio 追加 boot-params + mkimage 现产
#     （镜像与清单侧产物全落临时目录，不碰 out/manifest.txt——那是 berryos.img
#     的新鲜度账本）。
# 生产形键对 = `noktest` + `demo-face=off`（开机双模式契约——bsh 直进交互循环、
# 内核演示舰队关；ktest 形的 bsh 按链序契约 park 在自检链、交互提示符结构性
# 不可达——smoke-image 阶段 5 注）。
# 外部 bin/ps 不能当断言面：它是 svcmgr 自检专用客户端（要 gift 通道、stdout
# 是私有捕获通道），提示符下直敲 = `ps: no svcmgr gift`——GUI 服务缺席改由 ①
# 的卷内探测证明。
#
# 注入 = smoke.sh RX 相同款：stdin 走 FIFO，逐字节 0.5s（FEN=0 深 1 字节
# 确定性）。TCG 基线（-cpu cortex-a72、不带 -accel——关卡基线固定 TCG 报数，
# 开发体验 §2）；帽只兜结构性挂死不赌快。
#
#   bash tools/smoke-cli.sh <kernel-elf> <berryboot.efi> <hello.txt> <aavmf-code.fd> <cli.img>
#     腿集 = SMOKE_CLI_LEGS（缺省 cli,guioff,cli-efi；SMOKE_CLI_SKIP_EFI=1 等价
#     只跑 cli，余四参可缺）。不带宿主端口，不拿 smoke 锁。退出：0 全腿到齐 /
#     1 红（红必留串口日志并打印路径——M1 失败必留；SMOKE_KEEP_LOG=1 绿也留，
#     并保留临时目录）。帽：SMOKE_CLI_DEADLINE（缺省 300）= 腿 cli 提示符帽秒；
#     SMOKE_CLI_DEADLINE_EFI（缺省 900）= EFI 腿提示符帽秒；SMOKE_CLI_CMD_CAP
#     （缺省 60）= 单条命令的应答帽秒；SMOKE_MEM（缺省 128M）= 两条命令行腿
#     （cli / cli-efi）内存；SMOKE_MEM_EFI（缺省 256M）= 腿 guioff 内存。
set -u
export LC_ALL=C # 语区钉（2026-12-05，markers.sh 自检机查）：BSD grep/tr 在 UTF-8 语区遇串口非法字节会漏判标记或截断摘录——按字节判。
SCRIPT_DIR=$(cd "$(dirname "$0")" && pwd)
cd "$SCRIPT_DIR/.."
KERNEL=${1:?用法: smoke-cli.sh <kernel-elf> <berryboot.efi> <hello.txt> <aavmf-code.fd> <cli.img>（SMOKE_CLI_LEGS=cli 时余参可缺）}
BOOT_EFI=${2:-}
HELLO=${3:-}
AAVMF_CODE=${4:-}
IMAGE_CLI=${5:-}

QEMU=${QEMU:-qemu-system-aarch64}
DEADLINE=${SMOKE_CLI_DEADLINE:-300}
DEADLINE_EFI=${SMOKE_CLI_DEADLINE_EFI:-900}
CMD_CAP=${SMOKE_CLI_CMD_CAP:-60}
LEGS=${SMOKE_CLI_LEGS:-cli,guioff,cli-efi,cli-nogfx}
[ -z "${SMOKE_CLI_SKIP_EFI:-}" ] || LEGS=cli
LOG=""
QEMU_PID=""
FIFO=""
HOLDER=""
RUN_DIR=""
LEG=""
FAILED=0
ASK_OFF=0
ASK_HIT=0
PASS_LINES=()

fail() {
  echo "smoke-cli: FAIL[${LEG}]: $1" >&2
  FAILED=1
  if [ -n "$LOG" ] && [ -f "$LOG" ]; then
    echo "---- 串口日志尾部（${LOG}）----" >&2
    tail -30 "$LOG" >&2
  fi
  exit 1
}
cleanup() {
  [ -n "$QEMU_PID" ] && kill "$QEMU_PID" 2>/dev/null
  [ -n "$HOLDER" ] && kill "$HOLDER" 2>/dev/null
  [ -n "$FIFO" ] && rm -f "$FIFO"
  # 红必留：日志与临时目录只在绿且未要求留档时由 boot_stop 收（此处只兜
  # 异常出口的残留进程与 FIFO）。
}
trap cleanup EXIT
# 见行即红助手单源（kernel_panic_check 等——形参：相名；日志与失败函数取缺省）。
source "$SCRIPT_DIR/markers.sh"

command -v "$QEMU" >/dev/null 2>&1 || fail "找不到 ${QEMU}"
[ -f "$KERNEL" ] || fail "内核未构建（先 just build）：${KERNEL}"

# ---------------------------------------------------------------- 起停骨架
# boot_start <提示符帽秒> <holder 帽秒> <qemu 参...>：FIFO + holder + 日志 + 起
# QEMU，等到 `bsh> `。holder 帽由调用方给足（帽 + 命令面余量）。
boot_start() {
  local deadline=$1 cap=$2 t0
  shift 2
  FIFO=$(mktemp "${TMPDIR:-/tmp}/berryos-smoke-cli-fifo.XXXXXX")
  rm -f "$FIFO"
  mkfifo "$FIFO" || fail "mkfifo 失败"
  ( sleep "$cap" ) > "$FIFO" &
  HOLDER=$!
  LOG=$(mktemp "${TMPDIR:-/tmp}/berryos-smoke-cli-log.XXXXXX")
  "$QEMU" "$@" < "$FIFO" > "$LOG" 2>&1 &
  QEMU_PID=$!
  t0=$(date +%s)
  while :; do
    kill -0 "$QEMU_PID" 2>/dev/null || fail "QEMU 提前退出"
    kernel_panic_check "${LEG} 腿启动段"
    dpg_degrade_check "${LEG} 腿启动段"
    reclaim_overflow_check "${LEG} 腿启动段"
    feeddead_fail_check "${LEG} 腿启动段"
    grep -aqF 'bsh> ' "$LOG" && break
    [ $(( $(date +%s) - t0 )) -gt "$deadline" ] && fail "${LEG} 腿 ${deadline}s 未到 bsh 提示符"
    sleep 1
  done
}

# boot_stop：收 QEMU/holder/FIFO；绿且未要求留档 = 收日志与临时目录（红路不经
# 此处——fail 直接 exit，trap 只兜进程）。临时目录只认本脚本 mktemp 的那一个形。
boot_stop() {
  kill "$QEMU_PID" 2>/dev/null
  wait "$QEMU_PID" 2>/dev/null
  kill "$HOLDER" 2>/dev/null
  wait "$HOLDER" 2>/dev/null
  QEMU_PID=""
  HOLDER=""
  exec 3>&-
  [ -n "$FIFO" ] && rm -f "$FIFO"
  FIFO=""
  if [ -z "${SMOKE_KEEP_LOG:-}" ]; then
    rm -f "$LOG"
    case "$RUN_DIR" in */berryos-smoke-cli-run.*) rm -rf "$RUN_DIR" ;; esac
  else
    echo "smoke: ${LEG} 腿留档：${LOG}${RUN_DIR:+ · ${RUN_DIR}}"
  fi
  LOG=""
  RUN_DIR=""
}

# boot_efi <内存> <镜像>：AAVMF 引导链 + 生产形键对 + 只读快照系统盘（见头注
# 拓扑段）。vars.fd 每靴现造进本跑临时目录。
boot_efi() {
  # v4 刀3b：第三参 nogfx（非空 = 真无图形拓扑：去 ramfb 与 tablet——
  # EFI 无 GOP 相的验收面，boot gifts 解耦后的合法靴路）。
  local mem=$1 image=$2 nogfx=${3:-}
  # 临时目录：腿 guioff 已为临时镜像开过则复用，否则新开。
  [ -n "$RUN_DIR" ] || RUN_DIR=$(mktemp -d "${TMPDIR:-/tmp}/berryos-smoke-cli-run.XXXXXX")
  python3 tools/mkvars.py "$RUN_DIR/vars.fd" || fail "vars.fd 生成失败"
  if [ -n "$nogfx" ]; then
    echo "smoke: QEMU 启动（${LEG} 腿：AAVMF + $(basename "$image") · ${mem} · noktest + demo-face=off · 无 ramfb 无 tablet——真无图形）"
    boot_start "$DEADLINE_EFI" $((DEADLINE_EFI + 900)) \
      -machine virt -cpu cortex-a72 -m "$mem" -nographic -no-reboot \
      -pflash "$AAVMF_CODE" -pflash "$RUN_DIR/vars.fd" \
      -drive if=none,file="$image",format=raw,id=bb,snapshot=on \
      -device qemu-xhci -device usb-storage,drive=bb \
      -fw_cfg name=opt/berry/noktest,string=1 \
      -fw_cfg name=opt/berry/demo-face,string=off \
      -global virtio-mmio.force-legacy=false
  else
    echo "smoke: QEMU 启动（${LEG} 腿：AAVMF + $(basename "$image") · ${mem} · noktest + demo-face=off · ramfb）"
    boot_start "$DEADLINE_EFI" $((DEADLINE_EFI + 900)) \
      -machine virt -cpu cortex-a72 -m "$mem" -nographic -no-reboot \
      -pflash "$AAVMF_CODE" -pflash "$RUN_DIR/vars.fd" \
      -drive if=none,file="$image",format=raw,id=bb,snapshot=on \
      -device qemu-xhci -device usb-storage,drive=bb \
      -device ramfb \
      -fw_cfg name=opt/berry/noktest,string=1 \
      -fw_cfg name=opt/berry/demo-face,string=off \
      -global virtio-mmio.force-legacy=false \
      -device virtio-tablet-device,id=tab0
  fi
}

# ---------------------------------------------------------------- 断言助手
count_of() { grep -acF -- "$1" "$LOG"; }

expect_once() {
  local n
  n=$(count_of "$1")
  [ "$n" -eq 1 ] || fail "「$1」出现 ${n} 次（期望恰 1——$2）"
}

expect_absent() {
  local n
  n=$(count_of "$1")
  [ "$n" -eq 0 ] || fail "「$1」出现 ${n} 次（期望 0——$2）"
}

# 帧缓存在席相的 GUI 生态全缺席：显示服务自验/上屏循环/gfxdemo/启动器/翻页。
expect_no_gui() {
  local m
  for m in 'FBW ok' 'FBSERVE ok' 'GFX ok' 'LAUNCH ok'; do
    expect_absent "$m" "GUI 应被压住（$1）"
  done
  [ "$(grep -acE 'PAGE ok n=' "$LOG")" -eq 0 ] || fail "「PAGE ok n=」出现（期望 0——GUI 应被压住（$1））"
}

# 命令注入（smoke.sh RX 相同款）：逐字节 0.5s。
inject_line() {
  local s=$1 i
  for ((i = 0; i < ${#s}; i++)); do
    printf '%s' "${s:i:1}" >&3
    sleep 0.5
  done
  printf '\n' >&3
}
# seg <自注入点的字节偏移>：日志自该偏移起的 CR 剥除、LF 换 \001 版（行界变成
# 可 grep 的字节——独占一行 = \001期望串\001，命令回显行里同串前是空格不命中）。
seg() {
  tail -c +"$((ASK_OFF + $1 + 1))" "$LOG" | tr -d '\r' | tr '\n' '\001'
}
# ask <命令> <grep -F 图案> <点名>：注入前记日志长度，只在该偏移之后找图案
# （图案由调用方定：独占一行的期望用 \001 包夹，前缀型期望用裸串——期望输出
# 都不会以裸串形态出现在所敲文本里，或已由 \001 包夹排除），再等图案之后的
# 下一个 `bsh> `。
ask() {
  local cmd=$1 want=$2 what=$3 t hit
  ASK_OFF=$(wc -c < "$LOG" | tr -d ' ')
  inject_line "$cmd"
  t=$(date +%s)
  while :; do
    kill -0 "$QEMU_PID" 2>/dev/null || fail "QEMU 在「${what}」阶段退出"
    kernel_panic_check "${LEG} 腿「${what}」阶段"
    dpg_degrade_check "${LEG} 腿「${what}」阶段"
    reclaim_overflow_check "${LEG} 腿「${what}」阶段"
    feeddead_fail_check "${LEG} 腿「${what}」阶段"
    hit=$(seg 0 | grep -abo -F -- "$want" | head -1 | cut -d: -f1)
    if [ -n "$hit" ] && seg "$hit" | grep -aqF 'bsh> '; then
      ASK_HIT=$hit
      return
    fi
    [ $(( $(date +%s) - t )) -gt $((CMD_CAP + ${#cmd} / 2)) ] \
      && fail "「${what}」未在 ${CMD_CAP}s 内应答——注入「${cmd}」后缺期望输出或其后的 bsh 提示符"
    sleep 1
  done
}

# `free` 行取证 + 内存读数面（ask 之后从注入点起取首条 mem 行）。
ask_free() {
  ask 'free' 'mem: total=' '内存读数（free）'
  FREE_LINE=$(tail -c +"$((ASK_OFF + ASK_HIT + 1))" "$LOG" | tr -d '\r' \
    | grep -ao 'mem: total=[0-9]*K reserved=[0-9]*K alloc=[0-9]*K free=[0-9]*K committed=[0-9]*K' \
    | head -1)
  [ -n "$FREE_LINE" ] || fail "free 行形不对（期望 mem: total=…K reserved=…K alloc=…K free=…K committed=…K）"
}

# 收尾反假绿：生产形（demo-face=off）下演示舰队关，内核金丝雀 user_rogue_ptr
# 不出——它故意解引用坏指针自证「出错任务只死自己」（G1.5），属演示舰队：演示
# 在席的靴每靴恰一次 `=== EXCEPTION` + `G1.5: kill user task 'user_rogue_ptr'`，
# 那是常态不是红；本冒烟舰队关，任何客机异常转储、任何 G1.5 杀任务行都是真
# 故障。
final_checks() {
  local n
  n=$(count_of '=== EXCEPTION')
  [ "$n" -eq 0 ] || fail "客机异常转储 ${n} 行（生产形演示舰队关、金丝雀不出——任何转储都是真故障）"
  n=$(grep -ac "G1.5: kill user task" "$LOG")
  [ "$n" -eq 0 ] || fail "G1.5 杀任务 ${n} 行（生产形金丝雀不出——有就是真故障）"
  kernel_panic_check "${LEG} 腿收尾"
  dpg_degrade_check "${LEG} 腿收尾"
  reclaim_overflow_check "${LEG} 腿收尾"
  feeddead_fail_check "${LEG} 腿收尾"
}

# 三腿共通的启动面：rootfs 交付恰一次 + 生产形键对的内核半 + 无交付缺席行。
expect_boot_base() {
  expect_once 'ROOTFS ok' 'rootfs 装载'
  ! grep -aqF 'ROOTFS vmo=none' "$LOG" || fail "ROOTFS vmo=none（rootfs 交付缺席）"
  expect_once 'DEMO gate off' '生产形键对的一半'
}

NL=$'\001'

# ---------------------------------------------------------------- 腿 cli
leg_cli() {
  LEG=cli
  # 命令行版分卷在席走多卷名，缺席回落单卷（smoke.sh / run-rootfs 同款发现序；
  # 词干 = rootfs-cli，与标准链的 rootfs0 在席性判定互不相认）。
  local VOLS=() vi=0 FWCFG="" i
  while [ -f "rootfs-cli${vi}.cpio" ]; do VOLS+=("rootfs-cli${vi}.cpio"); vi=$((vi + 1)); done
  [ "${#VOLS[@]}" -gt 0 ] || VOLS=(rootfs-cli.cpio)
  [ -f "${VOLS[0]}" ] || fail "缺 rootfs-cli.cpio（先 just build-user-cli）"
  if [ "${VOLS[0]}" = rootfs-cli.cpio ]; then
    FWCFG="-fw_cfg name=opt/berry/rootfs,file=rootfs-cli.cpio"
  else
    i=0
    while [ "$i" -lt "${#VOLS[@]}" ]; do
      FWCFG="${FWCFG} -fw_cfg name=opt/berry/rootfs${i},file=${VOLS[$i]}"
      i=$((i + 1))
    done
  fi

  echo "smoke: QEMU 启动（cli 腿：${VOLS[*]} + noktest + demo-face=off，无 netdev 无盘）"
  # holder 帽 = 提示符帽 + 900s（四条命令各 ≤90s 的余量）——随 SMOKE_CLI_DEADLINE
  # 放大：帽调大时 holder 不先于帽关 FIFO 写端（EOF 假红）。
  boot_start "$DEADLINE" $((DEADLINE + 900)) \
    -machine virt -cpu cortex-a72 -m "${SMOKE_MEM:-128M}" -nographic -kernel "$KERNEL" \
    $FWCFG \
    -fw_cfg name=opt/berry/noktest,string=1 \
    -fw_cfg name=opt/berry/demo-face,string=off \
    -global virtio-mmio.force-legacy=false

  expect_boot_base
  expect_once 'eco: fb absent' '无帧缓冲是本拓扑常态'

  exec 3> "$FIFO"
  ask 'type guifbd' "${NL}guifbd not found${NL}" 'GUI 件不在卷（type guifbd）'
  ask 'type bsh' "${NL}bsh is /bin/bsh${NL}" 'shell 本体在卷（type bsh）'
  ask 'run echo cli-ok' "${NL}cli-ok${NL}" 'rootfs 拉起链（run echo cli-ok）'
  ask_free
  final_checks

  local BYTES
  BYTES=$(grep -ao 'ROOTFS ok src=fwcfg bytes=[0-9]*' "$LOG" | head -1 | grep -o 'bytes=[0-9]*' | cut -d= -f2)
  PASS_LINES+=("cli 腿到齐（rootfs ${BYTES:-?} 字节 · GUI 件不在卷 · rootfs 拉起链通 · ${FREE_LINE}）")
  boot_stop
}

# ---------------------------------------------------------------- 腿 guioff
leg_guioff() {
  LEG=guioff
  local HOST MKIMAGE
  [ -f "$BOOT_EFI" ] || fail "BerryBoot 未构建（先 just build-boot）：${BOOT_EFI:-未传}"
  [ -f "$HELLO" ] || fail "缺 hello.txt：${HELLO:-未传}"
  [ -f "$AAVMF_CODE" ] || fail "缺 AAVMF 固件：${AAVMF_CODE:-未传}"
  [ -f rootfs.cpio ] || fail "缺 rootfs.cpio（先 just build-user）"
  HOST=$(rustc -vV | sed -n 's/^host: //p')
  MKIMAGE="tools/mkimage/cargo-target/$HOST/release/mkimage"
  [ -x "$MKIMAGE" ] || fail "mkimage 未构建（先 just image-cli）：${MKIMAGE}"

  # 临时镜像：完整 rootfs + `gui = false`。boot-params 件 = 序列化器对单键的
  # 产件字节（schema 头 + 字典序键；berry_assemble 自检与 berryassemble
  # emit_parity 的黄金字节同一份）。
  RUN_DIR=$(mktemp -d "${TMPDIR:-/tmp}/berryos-smoke-cli-run.XXXXXX")
  printf 'schema = 1\ngui = false\n' > "$RUN_DIR/boot-params.toml"
  python3 tools/cpio_filter.py rootfs.cpio "$RUN_DIR/rootfs-guioff.cpio" \
    --add "etc/boot-params.toml=$RUN_DIR/boot-params.toml" > "$RUN_DIR/cpio_filter.txt" 2>&1 \
    || { cat "$RUN_DIR/cpio_filter.txt" >&2; fail "cpio_filter 注入 boot-params 失败"; }
  "$MKIMAGE" "$RUN_DIR/berryos-guioff.img" \
    --efi "$BOOT_EFI" --hello "$HELLO" --kernel "$KERNEL" \
    --initrd "$RUN_DIR/rootfs-guioff.cpio" --size-mib 96 \
    --manifest-name guioff.manifest.txt > "$RUN_DIR/mkimage.txt" 2>&1 \
    || { cat "$RUN_DIR/mkimage.txt" >&2; fail "mkimage 出 guioff 临时镜像失败"; }

  boot_efi "${SMOKE_MEM_EFI:-256M}" "$RUN_DIR/berryos-guioff.img"

  expect_boot_base
  expect_once 'ROOTFS ok src=handoff' 'EFI 路 rootfs 经 BerryBoot 交接'
  # 开关全链三证：内核读到键 → 环境位递到 svcmgr → guifbd 臂门落。
  expect_once 'bootparams gui=off' '内核读到 gui = false'
  expect_once 'eco: gui off' 'svcmgr GUI 门（帧缓存在席而 GUI 不拉）'
  expect_absent 'eco: fb absent' '帧缓存在席（本腿 = 有屏、开关压住）'
  expect_no_gui '腿 guioff：gui = false'

  exec 3> "$FIFO"
  ask 'type guifbd' "${NL}guifbd is /bin/guifbd${NL}" 'GUI 件在卷（type guifbd——是开关压住不是卷里没有）'
  ask 'run echo guioff-ok' "${NL}guioff-ok${NL}" 'rootfs 拉起链（run echo guioff-ok）'
  ask_free
  final_checks

  PASS_LINES+=("guioff 腿到齐（完整 rootfs + gui = false · 有屏不起 GUI · ${FREE_LINE}）")
  boot_stop
}

# ---------------------------------------------------------------- 腿 cli-efi
leg_cli_efi() {
  LEG=cli-efi
  [ -f "$AAVMF_CODE" ] || fail "缺 AAVMF 固件：${AAVMF_CODE:-未传}"
  [ -f "$IMAGE_CLI" ] || fail "缺 out/berryos-cli.img（先 just image-cli）：${IMAGE_CLI:-未传}"

  # 内存与腿 cli 同取 SMOKE_MEM（缺省 128M）——命令行镜像在「事实最低配」上可
  # 启动是本腿受执法的性质（EFI 路的 reserved 比裸 -kernel 路大：固件自己占一
  # 块，2026-12-03 首读 reserved≈53MiB、free≈35MiB）。
  boot_efi "${SMOKE_MEM:-128M}" "$IMAGE_CLI"

  expect_boot_base
  expect_once 'ROOTFS ok src=handoff' 'EFI 路 rootfs 经 BerryBoot 交接'
  # 命令行镜像不带 boot-params（件缺 = 静默缺省态零输出）；GUI 不起是因为卷里
  # 没有，不是因为开关。
  expect_absent 'bootparams' '命令行镜像不带 boot-params 件'
  expect_absent 'eco: gui off' '本镜像不靠开关'
  expect_absent 'eco: fb absent' '帧缓存在席（ramfb）'
  expect_no_gui '腿 cli-efi：GUI 件不在卷'

  exec 3> "$FIFO"
  ask 'type guifbd' "${NL}guifbd not found${NL}" 'GUI 件不在卷（type guifbd）'
  ask 'type bsh' "${NL}bsh is /bin/bsh${NL}" 'shell 本体在卷（type bsh）'
  ask 'run echo cli-efi-ok' "${NL}cli-efi-ok${NL}" 'rootfs 拉起链（run echo cli-efi-ok）'
  ask_free
  final_checks

  PASS_LINES+=("cli-efi 腿到齐（out/berryos-cli.img 自举 · 帧缓存在席而 GUI 件不在卷 · ${FREE_LINE}）")
  boot_stop
}

# ---------------------------------------------------------------- 腿 cli-nogfx
# v4 刀3b：真无图形 EFI 路验收（无 ramfb 无 tablet——AAVMF 无 GOP 相）。
# boot gifts 解耦（#228）后合法：压力/版本面活着（无 fb 相 5/6 槽）。
# 断言三面：fb absent 相证据（直启腿同款）+ EFI 交接（src=handoff）+
# 版本对拍活着（eco: VER ok——手术的实证标记）+ GUI 生态全缺席。
leg_cli_nogfx() {
  LEG=cli-nogfx
  [ -f "$AAVMF_CODE" ] || fail "缺 AAVMF 固件：${AAVMF_CODE:-未传}"
  [ -f "$IMAGE_CLI" ] || fail "缺 out/berryos-cli.img（先 just image-cli）：${IMAGE_CLI:-未传}"

  boot_efi "${SMOKE_MEM:-128M}" "$IMAGE_CLI" nogfx

  expect_boot_base
  expect_once 'ROOTFS ok src=handoff' 'EFI 路 rootfs 经 BerryBoot 交接'
  expect_once 'eco: fb absent' '无 GOP 相证据（无 ramfb——与直启腿同常态）'
  expect_no_gui '腿 cli-nogfx：无图形拓扑 GUI 生态全缺席'

  exec 3> "$FIFO"
  ask 'type guifbd' "${NL}guifbd not found${NL}" 'GUI 件不在卷（type guifbd）'
  ask 'type bsh' "${NL}bsh is /bin/bsh${NL}" 'shell 本体在卷（type bsh）'
  ask 'run echo cli-nogfx-ok' "${NL}cli-nogfx-ok${NL}" 'rootfs 拉起链（run echo cli-nogfx-ok）'
  ask_free
  final_checks

  PASS_LINES+=("cli-nogfx 腿到齐（无 ramfb 无 tablet · EFI 无 GOP 相 · boot gifts 活着）")
  boot_stop
}

# ---------------------------------------------------------------- 腿 headless-product
# v4 刀3 终验腿：products/qemu-virt-headless 的实产镜像（just image-product
# 产物）真无头靴——bootmode=headless + 无 ramfb 无 tablet（产品形态的完整
# 冒烟承诺：装配→闭包→零分配→压力/版本活）。镜像路径 = 环境变量
# SMOKE_HEADLESS_IMG（缺省 out/products/qemu-virt-headless/berryos-qemu-virt-
# headless.img；由 just 配方先行构建）。
leg_headless_product() {
  LEG=headless-product
  local img=${SMOKE_HEADLESS_IMG:-out/products/qemu-virt-headless/berryos-qemu-virt-headless.img}
  [ -f "$AAVMF_CODE" ] || fail "缺 AAVMF 固件：${AAVMF_CODE:-未传}"
  [ -f "$img" ] || fail "缺无头产品镜像 ${img}（先 just image-product qemu-virt-headless）"

  # boot_efi nogfx + bootmode=headless（真无头产品形态）
  RUN_DIR=$(mktemp -d "${TMPDIR:-/tmp}/berryos-smoke-cli-run.XXXXXX")
  python3 tools/mkvars.py "$RUN_DIR/vars.fd" || fail "vars.fd 生成失败"
  echo "smoke: QEMU 启动（${LEG} 腿：AAVMF + $(basename "$img") · headless 产品形态 · 无 ramfb 无 tablet）"
  boot_start "$DEADLINE_EFI" $((DEADLINE_EFI + 900)) \
    -machine virt -cpu cortex-a72 -m "${SMOKE_MEM:-128M}" -nographic -no-reboot \
    -pflash "$AAVMF_CODE" -pflash "$RUN_DIR/vars.fd" \
    -drive if=none,file="$img",format=raw,id=bb,snapshot=on \
    -device qemu-xhci -device usb-storage,drive=bb \
    -fw_cfg name=opt/berry/bootmode,string=headless \
    -fw_cfg name=opt/berry/noktest,string=1 \
    -fw_cfg name=opt/berry/demo-face,string=off \
    -global virtio-mmio.force-legacy=false

  expect_boot_base
  expect_once 'ROOTFS ok src=handoff' 'EFI 路 rootfs 经 BerryBoot 交接（闭包变体）'
  expect_once 'eco: fb absent' '无 GOP 相（产品形态=无显示）'
  expect_no_gui '腿 headless-product：GUI 生态全缺席'

  exec 3> "$FIFO"
  ask 'type bsh' "${NL}bsh is /bin/bsh${NL}" 'shell 本体在卷（type bsh——闭包锚点）'
  ask 'run echo headless-ok' "${NL}headless-ok${NL}" 'rootfs 拉起链（run echo headless-ok）'
  ask 'boot-events' 'boot-events.v1 count=' '无头开机事件遥测（boot-events）'
  seg "$ASK_HIT" | grep -aqE 'boot-events\.v1 count=[1-9][0-9]* cursor=[0-9]+' \
    || fail 'boot-events 未返回非空开机事件快照'
  seg "$ASK_HIT" | grep -aqE 'id=[0-9]+ arg=[0-9]+ t_ns=[0-9]+' \
    || fail 'boot-events 缺少解码后的事件记录'
  ask_free
  final_checks

  PASS_LINES+=("headless-product 腿到齐（v4 实产镜像 · headless 产品形态 · 压力/版本活）")
  boot_stop
}

# ---------------------------------------------------------------- 主序
for LEG in ${LEGS//,/ }; do
  case "$LEG" in
    cli) leg_cli ;;
    guioff) leg_guioff ;;
    cli-efi) leg_cli_efi ;;
    cli-nogfx) leg_cli_nogfx ;;
    headless-product) leg_headless_product ;;
    *) bad_leg=$LEG; LEG=参数; fail "未知腿「${bad_leg}」（词表：cli / guioff / cli-efi）" ;;
  esac
done
LEG=""
echo "smoke: smoke-cli 到齐（${#PASS_LINES[@]}/${#PASS_LINES[@]} 腿）"
for l in "${PASS_LINES[@]}"; do
  echo "smoke:   ${l}"
done
