#!/usr/bin/env bash
# BerryOS x86_64 最小集冒烟（P7-x0 起，ADR #41；P7-x4 五原语收官）。
#
# 独立关卡——不并入主 smoke.sh：主 smoke 的四跑是 ARM64 回归基线，x86 面以
# 独立入口并行存在（加法零扰）。P7-x4 收官起挂进 CI 面（ci.yml：cargo 直调
# 构建 + 本脚本，与 ARM64 smoke 同 job 串行）。
#
# 断言十标记（状态谓词，非竞速）：
#   1. "BerryOS boot (x86_64)" —— 32 位入口 → 长模式 → Rust main 全通；
#   2. "PVH ok" —— hvm_start_info magic/version 校验过（引导协议握手内容
#      活证，非仅串口能出字）；
#   3. "SCHEDSGI ok"（P7-x22）——直接递入 `on_sgi_resched` 的 x86 TrapFrame 形状；单核
#      `par_enabled()==false` gate 早退，`sgi_would_send_total` 恰不变（APIC/IPI真臂归SMP刀）；
#   4. "SCHEDKT ok"（P7-x14）—— 共享 berry-sched 的 owner-ACK ktest 子集（x86 单核
#      形，boot 屏蔽窗）：阻塞码序列恰 `1,2,5,0,8,0,7,0,6,0,4,2`——InvalidCpu /
#      PhaseMismatch / CurrentActive / ok / TransitPending / 清槽 ok / ReapqNotEmpty /
#      排水 ok / DepartedPending / 取回 ok / RqNotEmpty / 恢复 Online，八类阻塞码全覆盖；
#      ok 样本 summary 低字节 0 + bit16 quiescent，代际恰 +4——排空 ACK 判定序与 fixture
#      （强设 Draining / 空 CURRENT / 手搭 transit 槽 / 独占盒压 REAPQ·存离场槽）在
#      x86 HAL 上活证；
#   5. "TIMER ok" —— PIT 100Hz → 8259 IRQ0 → IDT 0x20 → sti 全链真中断
#      收满 100 拍（拍数只能来自 handler 递增——定时器链内容活证）；
#   6. "SCHEDHAL ok"（P7-x5/x6/x9）—— 调度 HAL 单核生命周期面自检：三掩码恰
#      {CPU0}、CPU0 Online 且四转换口恒 false、他核 Offline、tick 边界计数
#      达 goal-1 下限、代际计数两次 kt 推进恰 +1 递增、IRQ 帧尾全拍形状可信
#      且末帧 cs=8 / rip 落内核文本 / rflags.IF=1（值只能来自 sched_hal 静态
#      面——PIT handler 确实经唯一边界入口进调度面、timer_isr 桩确实把 CPU
#      中断帧尾递入的内容活证）、时间 face `clk=100`（PIT 拍计数即 vct：频率
#      100Hz、`ticks_to_ns(100)==1e9`、片长 10 拍）且 `now>=goal-1`（时钟读与
#      PIT 拍计数同源）、**调度器接线** `sched=1 rq=1 ack=2 heap=32KiB`（P7-x12：
#      共享 berry-sched 经 halface 链接进本 bin——klock_ops 四臂登记、init 落
#      CURRENT=IDLE、spawn 探针任务经 bump 堆拿 32 KiB kstack 入 RQ；快照如实读到
#      HAL 的 Online/掩码在位；ACK 码 2 = PhaseMismatch 对 Online 核是真值——排空
#      ACK 合同前提 Draining，单核 CPU0 不可下线故结构性不可达）、**tick 边界已接**
#      `rq=0 probe=3 sw=2`（P7-x13：探针任务经 tick 直派、醒 3 次、exit_current 切回
#      IDLE 并被 REAPQ 回收——boot 环能续跑到此行即「任务在 x86 上被共享调度器真跑过
#      并真退出」的内容活证；EOI 先于调度边界是前提，见 x86_timer_irq 注）、**用户任务
#      出生路径** `user=22 sw=3`（P7-x16：spawn_user → trampoline iretq 进 CPL3 → 在自己的
#      内核栈（TSS.rsp0 随任务）上做 syscall(60,5) 得 22 → syscall(2,22) 经 dispatch 分流
#      exit_current_with 切回 IDLE——每任务内核栈 + 用户态出生 + 用户态退出三件活证；
#      SYS 自证的 PING 计数不受污染：roundtrip 走专用号 60）、**用户态抢占**
#      `preA=1 backA=1 preB=1 backB=1`（P7-x17：A/B 的 tick deadline + pause 窗被真实
#      timer ISR 抢占，随后重新切入；callee-saved rbx/r12 canary 仍分别保真）；**双用户并存**
#      `userA=1 userB=1 utkA>0 utkB>0`（P7-x18：用户 B 以 r12d 携带28、独立用户栈页，与 A 在 RQ
#      里轮转出选；两码各归其主 ⟺ 两套 callee-saved/内核栈/TSS.rsp0 互不串扰）；**用户睡眠/唤醒**
#      C/D 先入 A/B keyed gate，不轮询在役数；C keyed Signaled 的真实时长允许同拍为0，且另有一次
#      独立纯 sleep 必须由 expire_timeouts 返回 Timeout（`tout=1`）；**运行期 coalesce 对照**
#      `coal=1 utility=1 restore=1`（P7-x21：D 以 UTILITY 出生，nr=65 注入 AOD pressure，门真开，
#      退出后 pressure/default 恢复）；**keyed wake** `sig=1 match=1 repeat0=1 dsig=1 dmatch=1 drepeat0=1`
#     （P7-x22/P7-x24/P7-x30：C/D 两路 WakeReason::Signaled，第二次同键/同信号均返回0）；
#      `gate=2 gatewake=2` 与四用户在役计数归零；boot watchdog 在早期回切丢失时立即输出 FAIL。
#   7. "EXC ok" —— ud2 触发 #UD(6)：dump 落串口后 rip+2 恢复续行 + rax 金丝
#      雀往返不变（异常门/桩帧/全量保存恢复三环的机器断言——恢复判定
#      EXC_RECOVERED 是状态谓词；EXC dump vec=6 行先于标记、形态可区分）；
#   8. "CTX ok" —— A/B 两内核任务在独立 .bss 栈上经 context_switch 严格
#      乒乓 128 轮：每轮双方互验对方计数，计数值只能来自真实交替切换而非
#      两个独立自增（callee-saved/rsp 保存恢复 + ret 弹入口的机器断言）；
#   9. "SYS ok" —— SYSCALL/SYSRET 全链：CPL3 用户程序 128 轮 syscall(1)
#      对拍回显 3i+7（错配即 ud2 → CPL3 #UD → EXC panic loud 快败），末轮
#      syscall(2) DONE 哨兵经 sys_kern_return 内核恢复路径归位 main——
#      SYS_COUNT/SYS_USER_OK 只能来自真实 CPL3↔CPL0 往返（MSR/TSS/用户段
#      U/S 授权任一环断则标记缺失）；
#   10. "X86 ok" —— 刀验收标记。
# 任何 FAIL 行 / "EXC panic" 出现即 FAIL（比标记缺失更快定位——意外向量走
# #GP(13) dump 后 halt，真异常 loud 死不给假绿）。
#
# QEMU 生命周期同 smoke.sh 纪律：后台拉起 + 按记录 PID kill（多会话共享本机，
# 禁 pkill）；-no-reboot 让早期三重故障直接退出（否则 SeaBIOS 重启循环刷日志）。
set -u
export LC_ALL=C # 语区钉（2026-12-05，markers.sh 自检机查）：BSD grep/tr 在 UTF-8 语区遇串口非法字节会漏判标记或截断摘录——按字节判。

SCRIPT_DIR=$(cd "$(dirname "$0")" && pwd)
cd "$SCRIPT_DIR/.."
source "$SCRIPT_DIR/paths.sh"   # 非交互 PATH 修补（同 smoke.sh）

# 内核路径 = 必传首参（just smoke-x86 经 X86_KERNEL 注入——单一事实源，
# 勿在本文件硬编码第二份；对抗审查实抓过的漂移面）。
KERNEL=${1:?用法：just smoke-x86（或显式传参：bash tools/smoke-x86.sh <内核 ELF>）}
QEMU=${QEMU:-qemu-system-x86_64}
DEADLINE=${SMOKE_X86_TIMEOUT:-15}

command -v "$QEMU" >/dev/null 2>&1 || { echo "smoke-x86: FAIL: 找不到 $QEMU" >&2; exit 1; }
[ -f "$KERNEL" ] || { echo "smoke-x86: FAIL: 内核未构建（先 just build-x86）：$KERNEL" >&2; exit 1; }

# 本脚本不编译，不需要创建额外 target。日志归调用者指定的临时目录。
LOG=$(mktemp "${TMPDIR:-/tmp}/berryos-smoke-x86.XXXXXX") || exit 1
QEMU_PID=""
cleanup() {
  if [ -n "$QEMU_PID" ]; then
    kill "$QEMU_PID" 2>/dev/null || :
    wait "$QEMU_PID" 2>/dev/null || :
  fi
  if [ "${SMOKE_KEEP_LOG:-0}" = 1 ]; then
    echo "smoke-x86: 串口日志保留：$LOG" >&2
  else
    rm -f -- "$LOG"
  fi
}
trap cleanup EXIT
trap 'exit 130' HUP INT TERM

fail() {
  echo "smoke-x86: FAIL: $1" >&2
  echo "---- 串口日志尾部（${LOG}）----" >&2
  tail -30 "$LOG" >&2
  exit 1
}

echo "smoke-x86: QEMU 启动（${KERNEL}）"
"$QEMU" -m 128M -nographic -no-reboot -kernel "$KERNEL" \
  < /dev/null > "$LOG" 2>&1 &
QEMU_PID=$!

MARKERS=("BerryOS boot (x86_64)" "PVH ok" "SCHEDSGI ok" "SCHEDKT ok" "TIMER ok" "SCHEDHAL ok" "EXC ok" "CTX ok" "SYS ok" "X86 ok")
t0=$(date +%s)
while :; do
  kill -0 "$QEMU_PID" 2>/dev/null \
    || fail "QEMU 提前退出（引导崩/拒收？）；日志尾部：$(tail -5 "$LOG" | tr '\n' ' ')"
  grep -q "X86 FAIL" "$LOG" && fail "内核自报 FAIL：$(grep 'X86 FAIL' "$LOG" | tail -1)"
  grep -q "EXC panic" "$LOG" && fail "异常面 panic：$(grep 'EXC panic' "$LOG" | tail -1)"
  missing=""
  for m in "${MARKERS[@]}"; do
    grep -qF "$m" "$LOG" || missing="${missing:+$missing }$m"
  done
  [ -z "$missing" ] && break
  [ $(( $(date +%s) - t0 )) -gt "$DEADLINE" ] && fail "${DEADLINE}s 标记未到齐，缺：$missing"
  sleep 1
done

# 标记恰一次（重复 = 引导脚本重入，PVH 不该有第二跳）
for m in "${MARKERS[@]}"; do
  n=$(grep -cF "$m" "$LOG" || true)
  [ "$n" -eq 1 ] || fail "标记非恰一次（n=${n}）：$m"
done

# 10 标记之外，关键状态字段也必须在同一条 SCHEDHAL 行上活证；否则标记不能假绿。
REQUIRED_EVIDENCE=(
  "userA=1 userB=1"
  "preA=1 backA=1 preB=1 backB=1"
  "sig=1 match=1 repeat0=1"
  "dsig=1 dmatch=1 drepeat0=1"
  "gate=2 gatewake=2 tout=1"
  "coal=1"
  "utility=1 restore=1"
)
sched_line=$(grep -F 'SCHEDHAL ok' "$LOG" | tr -d '\r')
for e in "${REQUIRED_EVIDENCE[@]}"; do
  [[ " $sched_line " == *" $e "* ]] || fail "SCHEDHAL 证据缺失：$e"
done
for key in utkA utkB; do
  [[ " $sched_line " =~ [[:space:]]$key=[1-9][0-9]*[[:space:]] ]] || fail "用户态 tick 证据缺失：$key"
done
[[ " $sched_line " =~ [[:space:]]userC=[0-9]+[[:space:]]userD=[0-9]+[[:space:]] ]] || fail "C/D 时长缺失"
grep -Eq 'SYS ok n=128([[:space:]]|$)' "$LOG" || fail 'SYS 往返次数必须为 128'

kill "$QEMU_PID" 2>/dev/null
wait "$QEMU_PID" 2>/dev/null
QEMU_PID=""
echo "smoke-x86: PASS（10 标记恰一次到齐）"
