#!/usr/bin/env bash
# BerryOS S-2b 副核参与冒烟——十二相（`docs/SMP-S2实施设计草案-v1.0.md` §5.1 起，
# 相 3-8 = S-3b/S-4/S-5b/S-5c 逐相增扩，相 9-10 = 九刀遗漏审计清偿增扩，相 11 =
# 回收排水刀的副核回收让点与跨核入槽取证，相 12 = 多核延杀的对核消费链取证；
# smoke-x86 同款独立形态——不并入主
# smoke、不进 CI：主 smoke 九跑是单核回归基线，零扰动）。
# 相 1 = 裸相（32 标记 +
# SMP 握手）；相 2 = rootfs 生态相（56 标记——markers.sh 单源动态计数，历史注释值曾 51/54 随刀漂移 + 对拍 client 对 + PAR 副核参
# 与活证）——rootfs 全链在 `-smp 2` 下绿 = E0「内核串行/用户并行」语义
# 等价的端到端证据；相 3-12 = 专项门（LB/ASIDR/TLBS/ALLOC/HT/PP/TLDUEL/
# PTCHURN/REAPSMP/TERM——各独立 boot，断言面见各相段注释与
# `docs/规则/07-测试与冒烟.md`）。
#
# **-smp 只进本线**：全仓带 `-smp 2` 的 QEMU 入口 = 本线（justfile run-smp /
# smoke-smp 本脚本）+ S-5d soak-smp 长跑单口（tools/soak-smp.sh，30min 级
# 不进 smoke——D1 裁决独立通道）；主 run/run-el2/run-rootfs/smoke 一律单核
#（S-1 单核零漂移硬线）。默认机型 + `-kernel` ELF 直加载（conduit 分型：HVC
# 只在默认机型被 QEMU 拦截为 PSCI——virtualization=on 下 HVC 从 EL1 陷阱到
# EL2 且不再拦截，VBAR_EL2=0 → PC=0 静默挂死，内核侧 BOOT_EL 门先行跳过）。
#
# 断言面（状态谓词，非竞速）：
#   1. `SMP ok ncores=2` 恰一次**按相各自成立**（两相两次 boot 各恰一次；
#      grep -cF 全串 = 1）——副核 PSCI CPU_ON → §3.2 十项 → hb1 → 主核
#      dump → release → hb2 握手全闭环的机器断言（两心跳都是内存状态断言，
#      非时序竞速——4-5a 纪律）；反向断言 `SMP: FAIL` / `SMP: skip` 不出现。
#      S-3a probe ② 起 + `SGI ok n=` 恰一次（CPU0→CPU1 SGI_RESCHEDULE 单发
#      → 副核消费臂收讫计数的端到端机器断言；`SGI ok` 归 smp_assertions
#      不进标记数组——主 smoke 单核结构性不触发，零漂移）。S-4 4-1 起 +
#      `SGI2 ok n=` 恰一次（CPU0→CPU1 SGI_TLB_SHOOTDOWN 单发 → 副核收端臂
#      全量失效+回执计数；同归 smp_assertions——前缀 SGI2/SGI3 与 `SGI ok`
#      互不子串、断言面零碰撞，单核相 TX 恒 0 主 smoke 零漂移）。
#   2. 相 1 裸相 32 标记 / 相 2 rootfs 相 56 标记全部出现（与主 smoke 同面
#      ——标记数组与 smoke.sh 运行时计数对拍，见下方机器守卫）。
#   3. switches 金丝雀 ≥3 条严格递增**按相**（任核本核槽命中 10000 倍数即整行
#      持 PRINT_LOCK 打印两槽和——序列单调不减为主态〔严格递增；等值残边
#      在对核同窗跨点+锁争用下理论可达，见 sched.rs bump_switches 注〕，§5.2）。
#   4. 相 2 专属：`ROOTFS vmo=none` 拒 + `app APPDEMO up` + EVS/SKT 宿主
#      对拍 client 完成行 + **PAR 副核参与活证**（裁决翻转 2026-10-31：E0
#      无 IPI + park 派发限频下真并行 witness 归 S-3——验收面 = PAR absent
#      行 `d1=`（副核 park 派发计数）非零；PAR ok 提前命中 = 超预期收益，
#      放行不拒）。
#   5. G-ver-2（版本管理标准 §3/§6）相 1 裸相 banner 门（审计洞③补面：
#      本线原无 banner 断言）：形态正则 + ident 非 nogit 拒——smoke.sh
#      主路同正则同形逐字复制。
#   6. 相 11 专属（回收排水刀）：`REAPSMP gate on` 自证行在席 + `REAPSMP ok`
#      恰一次 + 其 `park=` 值恰为 0（观察窗内副核 park 计数零增量——回收
#      让点后带着环上 Ready 任务的副核回环顶重查，不落 park）+ `xlen=` 值
#      不小于 8（这一批落进副核槽的枚数下界：家核为副核的条目落进了副核
#      槽）+ `xkick=` 值不小于 16（压队窗内进踢的支的次数——按目的核的
#      发送计数；目标核、SGI 号与栅不在判据内，踢的必要性也没有判据）；
#      `REAPSMP FAIL` / `KERNEL PANIC` 一出即红。
#   7. 相 12 专属（多核延杀刀）：`TERM gate on` 自证行在席 + `TERM ok` 恰一次
#      + 其 `k=` 值恰为 6（内核任务自标六形全过——系统调用返回边界两种到达态、
#      阻塞入口两种锁类、tick、自退链消费）+ `d1=`、`d2=`、`d3=`、`d4=` 值都不小于 1
#      （忙舰队、冻结舰队、整进程退出与让出舰队四支舰队的对核线程确实走了延杀消费）+ `k1=` 值不小于 1（发往
#      对核的延杀踢——按目的核的发送计数；到达没有判据）；另五个计数只作
#      证据；`TERM FAIL` / `KERNEL PANIC` 一出即红。
#
# 时限：双核 MTTCG 吞吐 ≈ 单核 0.61x（S-0 B 相）——一切帽 ×2 起步铁律
# （boot 120→240s / 金丝雀 180→400s / rootfs 420→840s）。**R3 首跑定标
# 义务**：脚本尾打印三数（boot 到齐墙钟 / 金丝雀行周期 / rootfs 相到齐
# 墙钟），任一数 > 帽 70% 即预授权 ×1.5 升档一次（只改一处定值——升档后
# 仍超 = R1 审计而非再升，§6 R3）。
#
# QEMU 生命周期同 smoke.sh 纪律：后台拉起 + 按记录 PID kill（多会话共享
# 本机，禁 pkill）；kill 后 wait + sleep 3（SIGTERM 后 QEMU 仍存活数秒
# ——P6 A-6 实证）。盘名专属 `disk.smp.img`（soak/B4 先例——防 mkfat
# 原地覆写兄弟线正挂载的活盘）；echod 起前 lsof 四端口让场检查
# （18080-18083——pgrep-only 场地等待盖不到「echod 已起 QEMU 未起」窗）。
set -u
export LC_ALL=C # 语区钉（2026-12-05，markers.sh 自检机查）：BSD grep/tr 在 UTF-8 语区遇串口非法字节会漏判标记或截断摘录——按字节判。

SCRIPT_DIR=$(cd "$(dirname "$0")" && pwd)
cd "$SCRIPT_DIR/.."
source "$SCRIPT_DIR/paths.sh"   # 非交互 PATH 修补（同 smoke.sh）

# 内核路径 = 必传首参（just smoke-smp 经 KERNEL 注入——单一事实源，勿在本
# 文件硬编码第二份；smoke-x86 对抗审查实抓过的漂移面）。
KERNEL=${1:?用法：just smoke-smp（或显式传参：bash tools/smoke-smp.sh <内核 ELF>）}
QEMU=${QEMU:-qemu-system-aarch64}
DEADLINE_BOOT=240      # 秒：相 1 boot 标记 + SMP 握手到齐（单核 120s ×2）
DEADLINE_CANARY=400    # 秒：等 ≥3 条 switches 金丝雀（单核 180s ×2；双核
                       # MTTCG 0.61x 吞吐 + 金丝雀行周期变长）
DEADLINE_ROOTFS=840    # 秒：相 2 rootfs 相标记到齐（主 smoke 420s ×2）
DEADLINE_PAR=300       # 秒：PAR 行（ok/absent）落窗轮询——探针预算 240s
                       # （120 轮 × 2s）+ 余量；裸相窗结构性打不出（探针预算
                       # ≥ 相窗），断言只挂 rootfs 相
DEADLINE_LB=240        # 秒：相 3 `LB ok` 行轮询帽（F-A7 帽序②：锚点在标记
                       # 轮询后起算——boot 墙钟不占帽）。guest 侧分层：子收割
                       # 帽 90s（义务⑤帽序③,与 240 禁打平竞速）×2 TCG 系数
DEADLINE_ASIDR=240     # 秒：相 4 `ASIDR ok` 行轮询帽（DEADLINE_LB 同款帽序②；
                       # 任务四步全快路径——快进/取号/广播/回执等待,无收割长跑）
DEADLINE_TLBS=240      # 秒：相 5 `TLBS ok` 行轮询帽（帽序②同前；guest 侧
                       # 分层：warm 栅障 8s + canary 收割 8s 双帽（TCG 半速
                       # ≈ 16s 墙钟 ×2）+ spawn/风暴余量——两帽之和远小于本帽）
DEADLINE_STORM=240     # 秒：相 6 `ALLOC ok` / 相 7 `HT ok` / 相 8 `PP ok` /
                       # 相 9 `TLDUEL ok` / 相 10 `PTCHURN ok` / 相 11 `REAPSMP ok`
                       # 行轮询帽
                       #（S-5b/c 与清偿两相及回收排水刀一相，帽序②同前；guest 侧
                       # budget 8s×2 TCG + spawn 余量——64 轮 × 5 人 churn / 320 轮
                       # ping-pong 对打均在 8s budget 内对账；相 9 对飞臂
                       # 秒级、相 10 页表帧 churn 同帽沿用；相 11 的帽自 QEMU 起后
                       # 起算、含开机，探针窗两幕各秒级）
DEADLINE_TERM=360      # 秒：相 12 `TERM ok` 行轮询帽（自 QEMU 起后起算、含开机：
                       # 探针先等开机验收链走完至多 20 秒，六形各等一格，三支舰队带铺开
                       # 各铺开一秒——TCG 半速下留足）
LB_TICK_TH=24          # 相 3 c1 下限（F-A5 定标 run10：4 线程 K=2 全改道 rq1
                       # 形态实测 c1=77 ≈ 每 16s 边 ~40 tick 量级;24 ≈ 1/3——
                       # 区分「副核得货死（c1=0）」与「活」,余量防轮转波动）
CLIENT_CMP_CAP=60      # 秒：对拍 client 收割帽（guest 标记已到后的透传余量；
                       # 主 smoke 30s ×2——§5.1「evs/skt 对拍 30→60s」）
# evsclient 帽 env 覆盖（§5.1：TOTAL 480→960「client 帽 ≥ 相帽 + 60s」/
# ATTEMPT 45→90「内帽 60 < 尝试帽」帽序——vnet 内帽整族 ×2 后 45 倒挂）。
export BERRY_EVS_TOTAL_CAP_S=960
export BERRY_EVS_ATTEMPT_CAP_S=90

command -v "$QEMU" >/dev/null 2>&1 || { echo "smoke-smp: FAIL: 找不到 $QEMU" >&2; exit 1; }
[ -f "$KERNEL" ] || { echo "smoke-smp: FAIL: 内核未构建（先 just build）：$KERNEL" >&2; exit 1; }

# QEMU 严格串行（多会话共享本机）：起跑前等字段空（占位 → 15s 重试，至多
# 5 轮后 loud 退——不抢跑、不 pkill 别人的 run）。十二相 QEMU 起前各查一次。
# 匹配面 = 本仓 QEMU 签名（同 bench.py QEMU_GUARD_PATTERN，2026-11-04 收窄：
# aarch64 恒 -machine virt / x86·EFI 恒 -kernel；宿主 Android/AVD 模拟器两签名
# 皆无，不误伤——裸 qemu-system 会把用户模拟器在场误判成字段被占）。
field_wait() {
  local waited=0
  while pgrep -f 'qemu-system.*(-machine virt|-kernel)' >/dev/null 2>&1; do
    waited=$((waited + 1))
    [ "$waited" -gt 5 ] && { echo "smoke-smp: FAIL: QEMU 字段被占（本仓签名 pgrep 非空），放弃" >&2; exit 1; }
    echo "smoke-smp: QEMU 字段被占，等待 15s（第 ${waited} 轮）…" >&2
    sleep 15
  done
}

LOG=$(mktemp "${TMPDIR:-/tmp}/berryos-smoke-smp.XXXXXX")
# per-boot 串口轮转（smoke.sh 同款刀法，f4 复验 minor C 移植）：每 QEMU
# boot 一份日志，$LOG 恒指当前 boot。此前八相顺序截断同文件——后相抹前相
# 现场（SMOKE_KEEP_LOG 也只余末相）；本刀起各相 launch 前 rotate_log 换档，
# SMOKE_KEEP_LOG=1 时十二 boot 各留档、失败全尸逐相保全。
LOGS=("$LOG")
# 见行即红四助手（退出回收队列溢出行、svcmgr 自验臂失败行、按需调页自供族降级行、
# 内核断言停机行）单源 = tools/markers.sh 的 reclaim_overflow_check、feeddead_fail_check、
# dpg_degrade_check 与 kernel_panic_check（smoke.sh、
# smoke-image.sh 同一助手；相名实参报错点名）。按需调页那一族在裸相与专项相里也跑，
# 只有这里与 poll_markers 核得到它的降级行（2026-12-01：裸相里它静默失败了很久）。

rotate_log() {
  reclaim_overflow_check "上一相" # 换档前核上一相的日志（裸门控相不经 poll_markers，只在这里被核到）
  kernel_panic_check "上一相"
  dpg_degrade_check "上一相"
  LOG=$(mktemp "${TMPDIR:-/tmp}/berryos-smoke-smp.XXXXXX")
  LOGS+=("$LOG")
}
EVS_LOG=""; SKT_LOG=""; ECHO_LOG=""
QEMU_PID=""; EVS_PID=""; SKT_PID=""; ECHO_PID=""

cleanup() {
  local p
  for p in "$QEMU_PID" "$SKT_PID" "$EVS_PID" "$ECHO_PID"; do
    [ -n "$p" ] || continue
    kill "$p" 2>/dev/null
    wait "$p" 2>/dev/null
  done
  # SIGTERM 后 QEMU 仍存活数秒并继续刷串口（P6 A-6 实证）——断言前日志须已
  # 落定，kill+wait 后再 sleep 3 收尾。
  [ -n "$QEMU_PID" ] && sleep 3
  if [ -n "${SMOKE_KEEP_LOG:-}" ]; then
    for lg in "${LOGS[@]}"; do
      echo "smoke-smp: 串口日志保留：$lg" >&2
    done
    for p in "$EVS_LOG" "$SKT_LOG" "$ECHO_LOG"; do
      [ -n "$p" ] && echo "smoke-smp: 客户端日志保留：$p" >&2
    done
  else
    rm -f "${LOGS[@]}"
    rm -f "$EVS_LOG" "$SKT_LOG" "$ECHO_LOG"
  fi
}
trap cleanup EXIT

fail() {
  echo "smoke-smp: FAIL: $1" >&2
  # 失败即自动留全尸（2026-11-01 相 3 时敏 flake 归因教训：tail -40 截掉
  # PC/FAR/SPSR 行 + cleanup 删原件 = 现场不可逆丢失，差分压测被迫盲跑）。
  # 成功路径不受影响（照旧即弃；SMOKE_KEEP_LOG 仍管全量保留）。
  # per-boot 轮转起（f4 复验 minor C）全相留档：逐 boot 各存一份（旧形态
  # 只存当相——前相现场随截断不可逆丢失）。
  local keep i=1 ts
  ts=$(date +%Y%m%d-%H%M%S)
  mkdir -p out 2>/dev/null
  for lg in "${LOGS[@]}"; do
    keep="out/smoke-smp-fail.$ts.p${i}.log"
    cp "$lg" "$keep" 2>/dev/null && echo "smoke-smp: 失败全尸已存：$keep" >&2
    i=$((i+1))
  done
  echo "---- 串口日志尾部（${LOG}）----" >&2
  tail -40 "$LOG" >&2
  # 客户端死因随失败即打印不留文件（smoke.sh 同款纪律）。
  for p in "echod:$ECHO_LOG" "evsclient:$EVS_LOG" "sktclient:$SKT_LOG"; do
    local lg="${p#*:}"
    if [ -n "$lg" ] && [ -s "$lg" ]; then
      echo "---- ${p%%:*} 日志尾部（${lg}）----" >&2
      tail -10 "$lg" >&2
    fi
  done
  echo "--------------------------------" >&2
  exit 1
}

# ai_probe 探针刀（2026-12-04）：开机演示绑定策略表的窗口内，表若被别的写者（berry-power
# 的提交）顶过，内核只观测不断——probe 与演示各打一行 `policy table replaced during the
# bind window`，收官标记写 `clamp=skipped(table replaced)`。修前这种情形是整机 panic
# （kernel_panic_check 抓）；修后靴照走、夹取执法那一验被跳过——自检形里它必须一次都
# 不发生，发生了就红，不许静默少测。带 rootfs 的各相收尾调（berry-power 在 rootfs 里才起）。
ai_takeover_check() {
  local label="$1" log="${2:-$LOG}" failfn="${3:-fail}" got
  got=$(LC_ALL=C grep -acF 'policy table replaced during the bind window' "$log" 2>/dev/null)
  [ "$?" -le 1 ] || got=""
  case "$got" in
    ''|*[!0-9]*) "$failfn" "策略表顶替观测行无从判起（${label}——串口日志缺席或读失败：${log:-未传}）"; return 1 ;;
  esac
  [ "$got" -eq 0 ] && return 0
  "$failfn" "开机演示的窗口内策略表被别的写者顶过（${label}，观测行 ${got} 行）——夹取执法那一验被跳过；查 berry-power 的提交时刻与宿主载荷：$(LC_ALL=C grep -a -F 'policy table replaced during the bind window' "$log" | LC_ALL=C tr -d '\000' | head -2 | tr '\n' ' ')"
  return 1
}

# 标记断言：DEMO ok / TAB ok 特判（smoke.sh 同款——AIDEMO ok 子串混叠 P5
# 实抓；TAGTAB ok 前邻 G 排除 C-4 实抓，真标记前驱可为任意大写矩阵字母
# 故只排 G）；其余裸 grep -qF。
assert_marker() {
  if [ "$1" = "DEMO ok" ]; then
    grep -qE '(^|[^I])DEMO ok' "$LOG"
  elif [ "$1" = "TAB ok" ]; then
    grep -qE '(^|[^G])TAB ok' "$LOG"
  else
    grep -qF "$1" "$LOG"
  fi
}

# 标记单源：双数组与 smoke.sh 共用 tools/markers.sh（S-5 后测试基建收尾
# 刀落——原「复制 + awk 计数对拍」§5.1 最低限度方案退役，漂移面构造性
# 消失；防假绿非空兜底随单源文件内置）。元素约束（不含 `)`/引号）见
# markers.sh 头注。
source "$SCRIPT_DIR/markers.sh"

# SMP 按相断言：SMP ok 恰一次（重复 = 副核路径重入；缺失已由标记轮询覆盖）
# + 副核报告行在席（mpidr/ctx 回显/per-core 寄存器——超时 dump 的诊断源；
# 哨兵 's' 紧邻其前 = UART 单写者纪律的可观测面）。
smp_assertions() {
  local label="$1" n
  n=$(grep -cF "SMP ok ncores=2" "$LOG" || true)
  [ "$n" -eq 1 ] || fail "$label SMP 标记非恰一次（n=${n}）：SMP ok ncores=2"
  grep -q "SMP: sec up" "$LOG" || fail "$label 缺副核报告行 SMP: sec up"
  # S-3a probe ②：SGI 收讫标记恰一次（超时面已由 `SMP: FAIL` 反向快败覆盖）。
  n=$(grep -cF "SGI ok n=" "$LOG" || true)
  [ "$n" -eq 1 ] || fail "$label SGI ok 非恰一次（n=${n}）——S-3a SGI_RESCHEDULE 收讫链断（发/投/收讫计数三面查）"
  # S-4 4-1 probe ④：TLB shootdown 回执标记恰一次（超时面同由 `SMP: FAIL`
  # 反向快败覆盖——`SMP: FAIL sgi2 timeout` 同前缀）。
  n=$(grep -cF "SGI2 ok n=" "$LOG" || true)
  [ "$n" -eq 1 ] || fail "$label SGI2 ok 非恰一次（n=${n}）——S-4 4-1 SGI #2 回执链断（banked 使能/发送/投递/收端全量失效/回执计数四面查）"
}

# 标记轮询公共体：QEMU 活着 + SMP: FAIL/skip 反向快败 + （可选）SMP ok
# 首现 + 数组逐项到齐；超时 FAIL 带缺失清单。
poll_markers() {
  local dl="$1" label="$2" with_smp="$3"; shift 3
  local -a ms=("$@")
  local t0 missing m
  t0=$(date +%s)
  while :; do
    kill -0 "$QEMU_PID" 2>/dev/null \
      || fail "QEMU 提前退出（${label}）；日志尾部：$(tail -5 "$LOG" | tr '\n' ' ')"
    grep -q "SMP: FAIL" "$LOG" && fail "SMP 握手自报 FAIL（${label}）：$(grep 'SMP: FAIL' "$LOG" | tail -1)"
    grep -q "SMP: skip" "$LOG" && fail "SMP 被跳过（${label}——错机型/错旗？）：$(grep 'SMP: skip' "$LOG" | tail -1)"
    # svcmgr 自验臂的响亮失败行见行即红（tools/markers.sh 的 feeddead_fail_check
    # ——成功行与失败行互斥，只等成功行要等满标记帽）；退出回收队列溢出行同。
    feeddead_fail_check "$label"
    reclaim_overflow_check "$label"
    kernel_panic_check "$label"
    dpg_degrade_check "$label"
    missing=""
    if [ "$with_smp" = "1" ]; then
      grep -qF "SMP ok ncores=2" "$LOG" || missing="SMP ok ncores=2"
    fi
    for m in "${ms[@]}"; do
      assert_marker "$m" || missing="${missing:+$missing }$m"
    done
    [ -z "$missing" ] && break
    [ $(( $(date +%s) - t0 )) -gt "$dl" ] && fail "$label 标记 ${dl}s 未到齐，缺：$missing"
    sleep 1
  done
}

# 金丝雀公共体：≥3 条严格递增（awk 体沿主 smoke）+ R3 定标数②（行周期
# 均值 = 首→末墙钟 / 值跨度——观测面非断言面）。
canary_check() {
  local label="$1" dl="$2"
  local t_first="" v_first=0 v_last=0 n tc
  tc=$(date +%s)
  while :; do
    n=$(grep -c 'switches=' "$LOG" || true)
    if [ "${n:-0}" -ge 1 ] && [ -z "$t_first" ]; then
      t_first=$(date +%s)
      v_first=$(grep -o 'switches=[0-9]*' "$LOG" | head -1 | cut -d= -f2)
    fi
    [ "${n:-0}" -ge 3 ] && break
    kill -0 "$QEMU_PID" 2>/dev/null || fail "QEMU 在金丝雀阶段退出（${label}）"
    kernel_panic_check "${label} 金丝雀环"   # 环内快败：致命行落地即红，不等 3 条或帽
    dpg_degrade_check "${label} 金丝雀环"
    [ $(( $(date +%s) - tc )) -gt "$dl" ] \
      && fail "$label 金丝雀 ${dl}s 内不足 3 条（现有 ${n:-0}）"
    sleep 2
  done
  grep -o 'switches=[0-9]*' "$LOG" | cut -d= -f2 | awk '
    { if (NR>1 && $1<=prev) bad=1; prev=$1; n=NR }
    END { exit (bad || n<3) ? 1 : 0 }
  ' || fail "$label switches 序列非严格递增：$(grep -o 'switches=[0-9]*' "$LOG" | tr '\n' ' ')"
  v_last=$(grep -o 'switches=[0-9]*' "$LOG" | tail -1 | cut -d= -f2)
  if [ -n "$t_first" ] && [ "$v_last" -gt "$v_first" ]; then
    CAN_PERIOD_S=$(( ( $(date +%s) - t_first ) / (v_last - v_first) ))
    echo "smoke-smp: $label 金丝雀行周期 ≈ ${CAN_PERIOD_S}s/行（值 ${v_first}→${v_last}）"
  fi
}

# —— 对拍 client 对 + echod（smoke.sh 同款生命周期，帽随 §5.1 ×2）——
evs_client_start() {
  EVS_LOG=$(mktemp "${TMPDIR:-/tmp}/berryos-evsclient.XXXXXX")
  python3 tools/evsclient.py 18082 EVS > "$EVS_LOG" 2>&1 &
  EVS_PID=$!
}
evs_client_wait() {
  local label="$1" tc
  tc=$(date +%s)
  while ! grep -q 'EVS client ok n=2' "$EVS_LOG" 2>/dev/null; do
    kill -0 "$EVS_PID" 2>/dev/null \
      || fail "evsclient 提前退出（${label}）：$(tail -5 "$EVS_LOG" | tr '\n' ' ')"
    [ $(( $(date +%s) - tc )) -gt "$CLIENT_CMP_CAP" ] \
      && fail "$label EVS client ${CLIENT_CMP_CAP}s 未对拍完成（guest EVS ok 已到——查 EVS_LOG 重试诊断）"
    sleep 1
  done
  kill "$EVS_PID" 2>/dev/null
  wait "$EVS_PID" 2>/dev/null
  rm -f "$EVS_LOG"
  EVS_PID=""
  EVS_LOG=""
  echo "smoke-smp: $label EVS client 对拍完成（两连接 64B/24B 逐字节）"
}
# sktclient 懒启动（smoke.sh A3-3 首跑实抓形态）：watcher 等 guest `EVS ok`
# 后才 exec——QEMU 前起的 18083 SYN 重试流与 18082 帧同 RX 环排队，拖慢
# EVS 握手可见性；watcher 子壳 exec 成 python：SKT_PID 直杀两形态皆中。
skt_client_start() {
  SKT_LOG=$(mktemp "${TMPDIR:-/tmp}/berryos-sktclient.XXXXXX")
  ( until grep -q 'EVS ok' "$LOG" 2>/dev/null; do sleep 2; done
    exec python3 tools/evsclient.py 18083 SKT ) > "$SKT_LOG" 2>&1 &
  SKT_PID=$!
}
skt_client_wait() {
  local label="$1" tc
  tc=$(date +%s)
  while ! grep -q 'SKT client ok n=2' "$SKT_LOG" 2>/dev/null; do
    kill -0 "$SKT_PID" 2>/dev/null \
      || fail "sktclient 提前退出（${label}）：$(tail -5 "$SKT_LOG" | tr '\n' ' ')"
    [ $(( $(date +%s) - tc )) -gt "$CLIENT_CMP_CAP" ] \
      && fail "$label SKT client ${CLIENT_CMP_CAP}s 未对拍完成（guest SKT ok 已到——查 SKT_LOG 重试诊断）"
    sleep 1
  done
  kill "$SKT_PID" 2>/dev/null
  wait "$SKT_PID" 2>/dev/null
  rm -f "$SKT_LOG"
  SKT_PID=""
  SKT_LOG=""
  echo "smoke-smp: $label SKT client 对拍完成（fd 皮 server 段两连接 64B/24B 逐字节）"
}
echod_start() {
  ECHO_LOG=$(mktemp "${TMPDIR:-/tmp}/berryos-echod.XXXXXX")
  python3 tools/echod.py > "$ECHO_LOG" 2>&1 &
  ECHO_PID=$!
  local te
  te=$(date +%s)
  while ! grep -q 'listening on' "$ECHO_LOG" 2>/dev/null; do
    kill -0 "$ECHO_PID" 2>/dev/null \
      || fail "echod 启动失败（18080 被占？）：$(cat "$ECHO_LOG")"
    [ $(( $(date +%s) - te )) -gt 5 ] && fail "echod 5s 未 listening"
    sleep 0.2
  done
}
echod_stop() {
  [ -n "$ECHO_PID" ] || return 0
  kill "$ECHO_PID" 2>/dev/null
  wait "$ECHO_PID" 2>/dev/null
  rm -f "$ECHO_LOG"
  ECHO_PID=""
  ECHO_LOG=""
}

# ============ 相 1：裸相（32 标记 + SMP 握手 + 金丝雀） ============

field_wait
echo "smoke-smp: QEMU 启动（${KERNEL}，-smp 2，相 1 裸相）"
t_boot0=$(date +%s)
"$QEMU" -machine virt -cpu cortex-a72 -m 128M -nographic -smp 2 -kernel "$KERNEL" \
  < /dev/null > "$LOG" 2>&1 &
QEMU_PID=$!

poll_markers "$DEADLINE_BOOT" "裸相" 1 "${MARKERS[@]}"
# G-ver-2（版本管理标准 §3）：boot banner 形态断言——smoke.sh 主路同正则
# 同形逐字复制（审计洞③：SMP 线裸相原无 banner 门）：首匹配行须为
# `BerryOS boot <semver> (<ident>[ rustc<ver> dbg|rel])`。上方 poll_markers
# 的 MARKERS[0] "BerryOS boot" 子串断言原样保留——本行只加形态边不松子串
# 边；置轮询到齐后 = banner 行必已在席，断言零竞态。挂相 1 一处即足：十二
# 相同一 $KERNEL 同一 banner，逐相重断言零增量鉴别力。
grep -m1 'BerryOS boot' "$LOG" | grep -Eq "$BANNER_FORM_RE" \
  || fail "boot banner 形态缺：首匹配行应为 'BerryOS boot <semver> (<ident>[ rustc<ver> dbg|rel])'（版本管理标准 §3 G-ver-2；形态边单源 markers.sh BANNER_FORM_RE）；实得：$(grep -m1 'BerryOS boot' "$LOG" || echo '（日志无 BerryOS boot 行）')"
# 标准 §6 执法化（审计洞②：原纯人律无机器门）：ident 非 nogit 拒——nogit
# 标识产物不得对外发布（无归因能力的构建仅限本地调试），冒烟门是发布链
# 前闸，nogit 构建过门即违规。门 = 首 banner 行含 nogit 即红（行内唯一可
# 含该串的段 = ident——semver/rustc/profile 段均数字与固定词）；与
# smoke.sh 主路同形同正则。
grep -m1 'BerryOS boot' "$LOG" | grep -q 'nogit' \
  && fail "boot banner ident 为 nogit：nogit 标识产物不得对外发布/进发布链（版本管理标准 §6——无归因能力的构建仅限本地调试）；实得：$(grep -m1 'BerryOS boot' "$LOG")"
SMP_BOOT_WALL=$(( $(date +%s) - t_boot0 ))
smp_assertions "相 1"
echo "smoke-smp: 相 1 SMP 握手 + boot 标记 ${#MARKERS[@]}/${#MARKERS[@]} 到齐（墙钟 ${SMP_BOOT_WALL}s）"

canary_check "相 1" "$DEADLINE_CANARY"

# S-3c c-2c KL 争用观测（非门禁）：每相末条金丝雀 kl=（C20 收缩前后对照基线）。
# 门控相（4-12）常缺 = 设计内：canary 行按金丝雀时间节流 CANARY_PERIOD=15s vct 打印（探针族退役刀 2026-11-19 起换计数节流——与切换率解耦，慢机必在）
# 倍数时打行——门控压测相本核槽切换 <10000 无行可取（S-5f 相 8 留档串口
# 全程 0 行 canary 实证系旧 100 档期证据）；观测面非门禁，缺 ≠ 断链。
kl_last=$(grep -o ' kl=[0-9]*' "$LOG" | tail -1 | cut -d= -f2)
echo "smoke-smp: 相 1 KL 争用观测（非门禁）：kl=${kl_last:-缺(本核槽<10000)}"

kernel_panic_check "相 1 guest panic"
dpg_degrade_check "相 1 guest panic"
kill "$QEMU_PID" 2>/dev/null
wait "$QEMU_PID" 2>/dev/null
QEMU_PID=""

# ============ 相 2：rootfs 生态相（标记数随 markers.sh 单源，现 56 + 对拍 client + PAR 活证） ============

# rootfs 卷前置检查（§5.1 随迁件②：justfile smoke-smp 已挂 build-user 依赖；
# 手跑裸脚本时缺产物 = loud 快败，不烧 840s DEADLINE 才红）。
[ -f rootfs.cpio ] || fail "缺 rootfs.cpio（build-user 应产出——先 just build-user / just smoke-smp）"
# fw_cfg 多卷发现环（§5.1 随迁件①，smoke.sh 同款：rootfs0..9 连续前缀拼接，
# 缺席回落旧名单单卷——mkcpio 主路恒走 --split 32 多卷产链，rootfs0.cpio
# 已达单卷帽 32MiB 九成，硬编码单卷名随时踩墙）。
FWCFG=""
vi=0
while [ -f "rootfs$vi.cpio" ]; do
  FWCFG="$FWCFG -fw_cfg name=opt/berry/rootfs$vi,file=rootfs$vi.cpio"
  vi=$((vi+1))
done
[ -n "$FWCFG" ] || FWCFG="-fw_cfg name=opt/berry/rootfs,file=rootfs.cpio"

# 盘名专属 disk.smp.img（§5.1 盘/端口行：防覆写兄弟线活盘；每跑重造 = 跨
# run 零残留）。LBA0 印章 = vblk LBA0 对拍锚（smoke.sh 同款）。
# mkfat 换轨第二波：造盘位切 Rust 件（paths.sh berryos_mkfat 单源，smoke.sh 同款）。
MKFAT=$(berryos_mkfat) || fail "mkfat 解析失败"
"$MKFAT" disk.smp.img || fail "mkfat 造盘失败（disk.smp.img）"
printf 'BERRYOSVBLK!' | dd of=disk.smp.img conv=notrunc status=none

# lsof 四端口让场（§5.1：18080-18083 任一 LISTEN = 兄弟线正用端口族——
# pgrep-only 场地等待盖不到「echod 已起 QEMU 未起」窗；端口与主 smoke 同值
# → 两线天然串行协议）。
if lsof -nP -iTCP:18080-18083 -sTCP:LISTEN >/dev/null 2>&1; then
  fail "18080-18083 端口族被占（lsof）——兄弟 smoke/soak 线在跑？两线串行协议，让场后重试"
fi
echod_start

rotate_log   # 日志分相换档（smoke.sh 同款 per-boot 轮转——后相不再抹前相现场）
evs_client_start
skt_client_start

field_wait
echo "smoke-smp: QEMU 启动（-smp 2，相 2 rootfs 相：fw_cfg rootfs 卷 + virtio-blk disk.smp.img + virtio-net hostfwd 三口）"
t_rootfs0=$(date +%s)
# GUI-4 段②：+virtio-tablet（id=tab0，无 QMP——INPUTP 注入往返不属本线；
# tablet 在席 = INPUT ok 照打，数组同步后断言恰好覆盖）。
# 命令行终端刀（2026-11-17）：+virtio-keyboard——SMP 面双设备认领实跑
# （分类门同 smoke.sh 四相；探针实证过单核双绿，SMP 首跑由本线覆盖）。
"$QEMU" -machine virt -cpu cortex-a72 -m 128M -nographic -smp 2 -kernel "$KERNEL" \
  $FWCFG \
  -global virtio-mmio.force-legacy=false \
  -drive if=none,id=drv0,format=raw,file=disk.smp.img,cache.writeback=off \
  -device virtio-blk-device,drive=drv0 \
  -netdev user,id=n0,hostfwd=tcp::18081-:18081,hostfwd=tcp::18082-:18082,hostfwd=tcp::18083-:18083 -device virtio-net-device,netdev=n0 \
  -device virtio-tablet-device,id=tab0 \
  -device virtio-keyboard-device,id=kb0 \
  < /dev/null > "$LOG" 2>&1 &
QEMU_PID=$!

# with_smp=1：SMP ok 首现与标记同轮询——握手静默缺失（无 FAIL 行）时快败，
# 不让「单核照跑生态链」的 run 烧满 840s 才被 smp_assertions 抓到。
# 自验臂成功行（ARM_MARKERS）并入同一轮询：只判失败行时，自验臂整条被
# 跳过（夹具缺席早返、调用点被删）冒烟照绿。
poll_markers "$DEADLINE_ROOTFS" "rootfs 相" 1 "${ROOTFS_MARKERS[@]}" "${ARM_MARKERS[@]}"
ROOTFS_WALL=$(( $(date +%s) - t_rootfs0 ))

smp_assertions "相 2"

# vmo 行须非降级形态（=none 即 seam 断：内核没把 rootfs 包进 VMO）。
grep -q 'ROOTFS vmo=none' "$LOG" \
  && fail "ROOTFS vmo=none（rootfs 在但 VMO 交付缺席——入机侧 seam 断）"
# app-0 a-2 证据层（波 4 裁决 B 随动重裁，smoke.sh 同款）：boot 批 [ui]
# app 入册不拉起——逐槽断 `app <id> gui deferred` 记账行（原
# `app APPDEMO up` boot 批拉起面退役；console=true 串口证据随迁 GUI 形
# gui8-smoke 点击 spawn）。
for id in APPDEMO SETTINGS FILES PHOTOS CAMERA CONTACTS MMS BROWSER TERMINAL; do
  grep -q "app $id gui deferred" "$LOG" \
    || fail "app $id gui deferred 缺失（裁决 B 入册记账——boot 批未见 [ui] 槽入册；查 eco: app 行）"
done

evs_client_wait "rootfs 相"
skt_client_wait "rootfs 相"

# —— PAR 副核参与活证（裁决翻转 2026-10-31：真并行 witness 归 S-3）——
# 探针 240s 预算（120 轮 × 2s）必落 rootfs 相窗内（裸相窗同长结构性打不出
# ——fix6 首跑实证）；absent 行诊断尾 `d1=` = 副核 park 派发计数，非零 =
# 参与活证（不要求满速——满速/真并行归 S-3 IPI 面）。PAR ok 提前命中 =
# witness 超预期收益，放行（其机器断言归 S-3 harness）。
tc=$(date +%s)
while ! grep -qE 'PAR (ok|absent)' "$LOG"; do
  kill -0 "$QEMU_PID" 2>/dev/null || fail "QEMU 在 PAR 轮询阶段退出"
  kernel_panic_check "PAR 环"   # 环内快败：致命行落地即红，不等 PAR 行或帽
  dpg_degrade_check "PAR 环"
  [ $(( $(date +%s) - tc )) -gt "$DEADLINE_PAR" ] \
    && fail "PAR 行 ${DEADLINE_PAR}s 未出（探针 240s 预算应已落窗——查 boot 期 PAR gate on 是否在席）"
  sleep 2
done
if grep -q 'PAR ok c0=' "$LOG"; then
  echo "smoke-smp: PAR ok 提前命中（witness）——$(grep 'PAR ok c0=' "$LOG" | tail -1)"
else
  d1=$(grep 'PAR absent' "$LOG" | tail -1 | grep -o ' d1=[0-9]*' | cut -d= -f2)
  [ -n "$d1" ] && [ "$d1" -gt 0 ] \
    || fail "PAR absent 行 d1=${d1:-缺}（副核 park 派发零活证——d1=0 = 副核从未摘入任务，S-2b 参与面破损）"
  echo "smoke-smp: PAR absent d1=${d1}（副核参与活证 ≥1 派发；真并行 witness 归 S-3）"
fi

canary_check "相 2" "$DEADLINE_CANARY"

# S-3c c-2c KL 争用观测（非门禁）：每相末条金丝雀 kl=（C20 收缩前后对照基线）。
# 门控相（4-12）常缺 = 设计内：canary 行按金丝雀时间节流 CANARY_PERIOD=15s vct 打印（探针族退役刀 2026-11-19 起换计数节流——与切换率解耦，慢机必在）
# 倍数时打行——门控压测相本核槽切换 <10000 无行可取（S-5f 相 8 留档串口
# 全程 0 行 canary 实证系旧 100 档期证据）；观测面非门禁，缺 ≠ 断链。
kl_last=$(grep -o ' kl=[0-9]*' "$LOG" | tail -1 | cut -d= -f2)
echo "smoke-smp: 相 2 KL 争用观测（非门禁）：kl=${kl_last:-缺(本核槽<10000)}"

kernel_panic_check "相 2 guest panic"
dpg_degrade_check "相 2 guest panic"
ai_takeover_check "相 2"
kill "$QEMU_PID" 2>/dev/null
wait "$QEMU_PID" 2>/dev/null
QEMU_PID=""
echod_stop

# ============ 相 3：LB 均衡验收（S-3b b-2 义务④；gated bare 第三 boot） ============
# fw_cfg `opt/berry/lb` 门控（RT/SOAK/PAR 同款机制——kernel boot 期 find_file
# 在位才 spawn lb_master + 注入 set_lb_match 判别 + 打 `LB gate on` 自证行）。
# 机制语义（子案 §9.6 + 9.2 裁决二）：lb_master 真 svc 链造 **单进程五任务**
# ——root 经 process_start（spread=false 恒家核,保进程 Alive/started）+ 4
# 计算线程经 thread_start（spread=true → place K=2 深度失衡**直路路由** rq1
# + SGI 醒 park 环；偷取为第二路径）→ wait_many（Thread TERMINATED）收割
# → `LB ok c0=Δ c1=Δ st1=Δ n=4`。直路与偷取同格合格（裁决二——路由形态
# 与断言解耦），tick 采样按 thread_key 归因（root 键天然排除）；两路径全坏
# 时 4 子单核墙钟串行跑完 n=4 仍凑齐——真断言在 c1 ≥ TH（副核得货,c0 为
# 观测面：K=2 按各环实深改道,bare boot rq0 常驻噪声 → 全落 rq1 时 c0 恒 0,
# run10 定谳）。

field_wait
rotate_log   # F-A12 跨 boot 混日志防线 + per-boot 轮转：相 3 换档
echo "smoke-smp: QEMU 启动（-smp 2，相 3 LB 相：fw_cfg lb gate + bare）"
t_lb0=$(date +%s)
"$QEMU" -machine virt -cpu cortex-a72 -m 128M -nographic -smp 2 -kernel "$KERNEL" \
  -fw_cfg name=opt/berry/lb,string=1 \
  < /dev/null > "$LOG" 2>&1 &
QEMU_PID=$!

# F-A7 帽序②：DEADLINE_LB 锚点在标记轮询**后**起算（boot 时间不占帽）。
tc=$(date +%s)
while ! grep -q 'LB ok c0=' "$LOG"; do
  kill -0 "$QEMU_PID" 2>/dev/null || fail "QEMU 在 LB 轮询阶段退出"
  kernel_panic_check "LB 阶段 guest panic（断言炸——读 panic 自报名行）"
  dpg_degrade_check "LB 阶段 guest panic（断言炸——读 panic 自报名行）"
  [ $(( $(date +%s) - tc )) -gt "$DEADLINE_LB" ] \
    && fail "LB ok ${DEADLINE_LB}s 未出（查 boot 期 LB gate on 是否在席——absent 即一票 FAIL，F-A4）"
  sleep 2
done
kernel_panic_check "LB 相 guest panic"
dpg_degrade_check "LB 相 guest panic"
LB_WALL=$(( $(date +%s) - t_lb0 ))

# F-A5 数值复验（run10 定谳形态）：宿主 grep -E 提 c0/c1/st1/n——**c0==0 且
# c1 ≥ TH 且 n==4**（裁决二「断言与路由形态解耦」：K=2 深度路由按各环实深
# 改道,bare boot rq0 常驻字母噪声 → 4 计算线程全落空队 rq1,c0 常态 0（K=2
# 读两环长度,不是构造:两环倒挂时会红,雷册 §A177）——
# 升硬门（路由形态漂移金丝雀,零漂声称执法化）;c1 ≥ TH 才证副核得货（直路/
# 偷取同格）,n=4 单独放行 = 零成本假绿;st1 依裁决二维持诊断位不进门禁。
# LB 行格式三面钉同值）。
lb_line=$(grep 'LB ok c0=' "$LOG" | tail -1)
echo "smoke-smp: ${lb_line}"
lb_c0=$(echo "$lb_line" | grep -o 'c0=[0-9]*' | cut -d= -f2)
lb_c1=$(echo "$lb_line" | grep -o 'c1=[0-9]*' | cut -d= -f2)
lb_n=$(echo "$lb_line" | grep -o 'n=[0-9]*' | cut -d= -f2)
[ -n "$lb_c0" ] && [ "$lb_c0" -eq 0 ] \
  || fail "LB c0=${lb_c0:-缺} ≠ 0（裸 boot rq0 路由形态漂移——结构性零金丝雀失守,F-A4）"
[ -n "$lb_c1" ] && [ "$lb_c1" -ge "$LB_TICK_TH" ] \
  || fail "LB c1=${lb_c1:-缺} < TH=${LB_TICK_TH}（副核得货活证缺失——直路/偷取两路径同格破损（裁决二）,n=4 凑齐不救,F-A4）"
[ -n "$lb_n" ] && [ "$lb_n" -eq 4 ] \
  || fail "LB n=${lb_n:-缺} ≠ 4（收割计数漂移——LB_CHILD_N 三面钉同值）"

# S-3c c-2c KL 争用观测（非门禁）：每相末条金丝雀 kl=（C20 收缩前后对照基线）。
# 门控相（4-12）常缺 = 设计内：canary 行按金丝雀时间节流 CANARY_PERIOD=15s vct 打印（探针族退役刀 2026-11-19 起换计数节流——与切换率解耦，慢机必在）
# 倍数时打行——门控压测相本核槽切换 <10000 无行可取（S-5f 相 8 留档串口
# 全程 0 行 canary 实证系旧 100 档期证据）；观测面非门禁，缺 ≠ 断链。
kl_last=$(grep -o ' kl=[0-9]*' "$LOG" | tail -1 | cut -d= -f2)
echo "smoke-smp: 相 3 KL 争用观测（非门禁）：kl=${kl_last:-缺(本核槽<10000)}"

kernel_panic_check "相 3 guest panic"
dpg_degrade_check "相 3 guest panic"
kill "$QEMU_PID" 2>/dev/null
wait "$QEMU_PID" 2>/dev/null
QEMU_PID=""

# ============ 相 4：ASID 回卷 quiesce 验收（S-4 4-3；gated bare 第四 boot） ============
# fw_cfg `opt/berry/asidroll` 门控（lb 同款机制）：boot 期双门过（smp_active
# + 具名项在席）→ spawn task_asidroll（①force_near_roll 快进 ②alloc 真回卷
# ——ASID 锁内代数 bump + 锁外武装（本核 vmalle1is + SGI #2 广播置闩）
# ③显式 roll_quiesce_check 驱动（IRQ 开零锁语境内联等待——内核任务无
# dispatch 尾等待点的等价面）④断言代数/回执前进）→ `ASIDR ok n=`（n = 全核
# 回执增量,≥1 = 对核已为本轮回卷做过全量失效——回卷 quiesce 回执链活证）。
# 断言面 = gate 自证行 + ok 行在席 + n≥1（bare boot 单任务单发,无相 1..3
# 恰一次复杂度）。锁外等待纪律（§3.2）与对飞面记录 → tlbshoot.rs 模块注。

field_wait
rotate_log   # F-A12 跨 boot 混日志防线 + per-boot 轮转：相 4 换档
echo "smoke-smp: QEMU 启动（-smp 2，相 4 ASID 回卷相：fw_cfg asidroll gate + bare）"
"$QEMU" -machine virt -cpu cortex-a72 -m 128M -nographic -smp 2 -kernel "$KERNEL" \
  -fw_cfg name=opt/berry/asidroll,string=1 \
  < /dev/null > "$LOG" 2>&1 &
QEMU_PID=$!

# F-A7 帽序②同款：锚点在标记轮询后起算。
tc=$(date +%s)
while ! grep -q 'ASIDR ok n=' "$LOG"; do
  kill -0 "$QEMU_PID" 2>/dev/null || fail "QEMU 在 ASIDR 轮询阶段退出"
  kernel_panic_check "ASIDR 阶段 guest panic（断言炸——读 panic 自报名行）"
  dpg_degrade_check "ASIDR 阶段 guest panic（断言炸——读 panic 自报名行）"
  [ $(( $(date +%s) - tc )) -gt "$DEADLINE_ASIDR" ] \
    && fail "ASIDR ok ${DEADLINE_ASIDR}s 未出（查 boot 期 ASIDR gate on 是否在席——absent 即门未过,guest 断言炸则有 panic 行）"
  sleep 2
done
kernel_panic_check "ASIDR 相 guest panic"
dpg_degrade_check "ASIDR 相 guest panic"
grep -q 'ASIDR gate on' "$LOG" \
  || fail "ASIDR gate on 自证行缺失（门未过——查 fw_cfg 注入与 smp_active 面）"
asidr_line=$(grep 'ASIDR ok n=' "$LOG" | tail -1)
echo "smoke-smp: ${asidr_line}"
asidr_n=$(echo "$asidr_line" | grep -o 'n=[0-9]*' | cut -d= -f2)
[ -n "$asidr_n" ] && [ "$asidr_n" -ge 1 ] \
  || fail "ASIDR n=${asidr_n:-缺} < 1（全核回执零前进——回卷 quiesce 回执链断：查 SGI #2 面/对飞记录）"

# S-3c c-2c KL 争用观测（非门禁）：每相末条金丝雀 kl=（C20 收缩前后对照基线）。
# 门控相（4-12）常缺 = 设计内：canary 行按金丝雀时间节流 CANARY_PERIOD=15s vct 打印（探针族退役刀 2026-11-19 起换计数节流——与切换率解耦，慢机必在）
# 倍数时打行——门控压测相本核槽切换 <10000 无行可取（S-5f 相 8 留档串口
# 全程 0 行 canary 实证系旧 100 档期证据）；观测面非门禁，缺 ≠ 断链。
kl_last=$(grep -o ' kl=[0-9]*' "$LOG" | tail -1 | cut -d= -f2)
echo "smoke-smp: 相 4 KL 争用观测（非门禁）：kl=${kl_last:-缺(本核槽<10000)}"

kernel_panic_check "相 4 guest panic"
dpg_degrade_check "相 4 guest panic"
kill "$QEMU_PID" 2>/dev/null
wait "$QEMU_PID" 2>/dev/null
QEMU_PID=""

# ============ 相 5：TLB shootdown canary 压测（S-4 4-4；gated bare 第五 boot） ============
# fw_cfg `opt/berry/tlbs` 门控（lb/asidroll 同款机制）：boot 期双门过 →
# spawn task_tlbs——canary 五步 × 双轮（SMP-S4 草案 §2 4-4 冻结规格
# 「decommit 与 Drop 双构造」）：每轮①预热（root 家核 + 4 写者钉到对核
# warm str 旧 VA 驻留 TLB + probe fault 汇报）②warm 栅障
# （Δprobe == 5 + 跨核断言）③unmap page0 + 还帧（PT 锁 + 本核 aside1 +
# SGI #2 广播——SVC dispatch 尾等回执,svc 返回即全核失效毕；round A =
# vmo_decommit（VMO 活）/ round B = handle_close→Drop（与生产 teardown
# 同机制））④复用（新 VMO 吸收还帧,不回 map 同 VA）⑤放行 flag → 写
# 旧 VA 期望 fault（Δcanary 恰 == 5 + Δhits[1][0]≥1 = 对核 stale 已被
# 广播打掉）。SVC 风暴面 = 写者轮询环每迭代一次 clock_read（对核满载荷
# 中发 shootdown）。变异标定（去 tlbi 证 canary 真 红）= 一次性验收步,
# 不入常驻 smoke（结论入判例兼 §5.1 答案）。
# 断言面 = gate 自证行 + ok 行在席 + n==10（2 轮 × 5 参与者,
# 与 main.rs TLBS_PARTICIPANTS 三面钉同值）。

field_wait
rotate_log   # F-A12 跨 boot 混日志防线 + per-boot 轮转：相 5 换档
echo "smoke-smp: QEMU 启动（-smp 2，相 5 TLB canary 相：fw_cfg tlbs gate + bare）"
"$QEMU" -machine virt -cpu cortex-a72 -m 128M -nographic -smp 2 -kernel "$KERNEL" \
  -fw_cfg name=opt/berry/tlbs,string=1 \
  < /dev/null > "$LOG" 2>&1 &
QEMU_PID=$!

# F-A7 帽序②同款：锚点在 QEMU 起后起算。
tc=$(date +%s)
while ! grep -q 'TLBS ok n=' "$LOG"; do
  kill -0 "$QEMU_PID" 2>/dev/null || fail "QEMU 在 TLBS 轮询阶段退出"
  kernel_panic_check "TLBS 阶段 guest panic（断言炸——读 panic 自报名行）"
  dpg_degrade_check "TLBS 阶段 guest panic（断言炸——读 panic 自报名行）"
  [ $(( $(date +%s) - tc )) -gt "$DEADLINE_TLBS" ] \
    && fail "TLBS ok ${DEADLINE_TLBS}s 未出（查 boot 期 TLBS gate on 是否在席——absent 即门未过,guest 断言炸则有 panic 行）"
  sleep 2
done
kernel_panic_check "TLBS 相 guest panic"
dpg_degrade_check "TLBS 相 guest panic"
grep -q 'TLBS gate on' "$LOG" \
  || fail "TLBS gate on 自证行缺失（门未过——查 fw_cfg 注入与 smp_active 面）"
tlbs_line=$(grep 'TLBS ok n=' "$LOG" | tail -1)
echo "smoke-smp: ${tlbs_line}"
tlbs_n=$(echo "$tlbs_line" | grep -o 'n=[0-9]*' | cut -d= -f2)
[ -n "$tlbs_n" ] && [ "$tlbs_n" -eq 10 ] \
  || fail "TLBS n=${tlbs_n:-缺} != 10（双轮 canary 命中不齐 = 有写入成功 = stale 残留 = shootdown 断链：查 SGI #2 广播/收端 vmalle1/unmap/decommit/Drop 路径——变异标定记录见判例）"

# S-3c c-2c KL 争用观测（非门禁）：每相末条金丝雀 kl=（C20 收缩前后对照基线）。
# 门控相（4-12）常缺 = 设计内：canary 行按金丝雀时间节流 CANARY_PERIOD=15s vct 打印（探针族退役刀 2026-11-19 起换计数节流——与切换率解耦，慢机必在）
# 倍数时打行——门控压测相本核槽切换 <10000 无行可取（S-5f 相 8 留档串口
# 全程 0 行 canary 实证系旧 100 档期证据）；观测面非门禁，缺 ≠ 断链。
kl_last=$(grep -o ' kl=[0-9]*' "$LOG" | tail -1 | cut -d= -f2)
echo "smoke-smp: 相 5 KL 争用观测（非门禁）：kl=${kl_last:-缺(本核槽<10000)}"

kernel_panic_check "相 5 guest panic"
dpg_degrade_check "相 5 guest panic"
kill "$QEMU_PID" 2>/dev/null
wait "$QEMU_PID" 2>/dev/null
QEMU_PID=""

# R3 首跑定标三数（观测面非断言面；任一数 > 帽 70% 即预授权 ×1.5 一次）。
echo "smoke-smp: R3 定标三数：boot=${SMP_BOOT_WALL}s（帽 ${DEADLINE_BOOT}s）/ 金丝雀≈${CAN_PERIOD_S:-?}s/行 / rootfs=${ROOTFS_WALL}s（帽 ${DEADLINE_ROOTFS}s）"

# ============ 相 6：ALLOC churn 压测（S-5b；gated bare 第六 boot） ============
# fw_cfg `opt/berry/alloc` 门控（前相同款机制）：boot 期双门过 → spawn
# task_alloc——双核 EL0 分配器 churn：root + 4 写者（spread→CPU1）×
# 64 轮 vmo create/commit/write/close（模板 __user_allocst，SP 自推导
# 窗口 + go-flag 基线语义）。验收 = err 全 0 + 完成轮数全满 + 水位恒等
# （allocated_pages() 终 == 基线——churn 帧全还）+ sw0/sw1 均严格增
# （双核参与证）。断言面 = gate 自证行 + ok 行在席 + n==320（64 轮 ×
# 5 参与者，与 main.rs STORM_ROUNDS × STORM_PARTICIPANTS / 模板 movz
# #64 三面钉同值）。

field_wait
rotate_log   # F-A12 跨 boot 混日志防线 + per-boot 轮转：相 6 换档
echo "smoke-smp: QEMU 启动（-smp 2，相 6 ALLOC churn 相：fw_cfg alloc gate + bare）"
"$QEMU" -machine virt -cpu cortex-a72 -m 128M -nographic -smp 2 -kernel "$KERNEL" \
  -fw_cfg name=opt/berry/alloc,string=1 \
  < /dev/null > "$LOG" 2>&1 &
QEMU_PID=$!

tc=$(date +%s)   # F-A7 帽序②同款：锚点在 QEMU 起后起算
while ! grep -q 'ALLOC ok n=' "$LOG"; do
  kill -0 "$QEMU_PID" 2>/dev/null || fail "QEMU 在 ALLOC 轮询阶段退出"
  kernel_panic_check "ALLOC 阶段 guest panic（断言炸——读 panic 自报名行）"
  dpg_degrade_check "ALLOC 阶段 guest panic（断言炸——读 panic 自报名行）"
  [ $(( $(date +%s) - tc )) -gt "$DEADLINE_STORM" ] \
    && fail "ALLOC ok ${DEADLINE_STORM}s 未出（查 ALLOC gate on 是否在席——absent 即门未过；水位恒等/双核 sw 断言炸则有 panic 行）"
  sleep 2
done
kernel_panic_check "ALLOC 相 guest panic"
dpg_degrade_check "ALLOC 相 guest panic"
grep -q 'ALLOC gate on' "$LOG" \
  || fail "ALLOC gate on 自证行缺失（门未过——查 fw_cfg 注入与 smp_active 面）"
alloc_line=$(grep 'ALLOC ok n=' "$LOG" | tail -1)
echo "smoke-smp: ${alloc_line}"
alloc_n=$(echo "$alloc_line" | grep -o 'n=[0-9]*' | cut -d= -f2)
[ -n "$alloc_n" ] && [ "$alloc_n" -eq 320 ] \
  || fail "ALLOC n=${alloc_n:-缺} != 320（churn 轮数不齐 = err 早断或超时——guest assert 行带 errs/dones/水位三元定位）"

# S-3c c-2c KL 争用观测（非门禁）：每相末条金丝雀 kl=（C20 收缩前后对照基线）。
# 门控相（4-12）常缺 = 设计内：canary 行按金丝雀时间节流 CANARY_PERIOD=15s vct 打印（探针族退役刀 2026-11-19 起换计数节流——与切换率解耦，慢机必在）
# 倍数时打行——门控压测相本核槽切换 <10000 无行可取（S-5f 相 8 留档串口
# 全程 0 行 canary 实证系旧 100 档期证据）；观测面非门禁，缺 ≠ 断链。
kl_last=$(grep -o ' kl=[0-9]*' "$LOG" | tail -1 | cut -d= -f2)
echo "smoke-smp: 相 6 KL 争用观测（非门禁）：kl=${kl_last:-缺(本核槽<10000)}"

kernel_panic_check "相 6 guest panic"
dpg_degrade_check "相 6 guest panic"
kill "$QEMU_PID" 2>/dev/null
wait "$QEMU_PID" 2>/dev/null
QEMU_PID=""

# ============ 相 7：HT 风暴压测（S-5b；gated bare 第七 boot） ============
# fw_cfg `opt/berry/ht` 门控（相 6 同款）：spawn task_ht——同 fleet 形态
# 换 event 风暴载荷（每轮 event_create→object_signal→handle_close，模板
# __user_htst）。被打的共享结构 = 子进程 handle 表（单进程五线程跨两核
# 共用一表，SVC_CLASS_SQ_RQ_TABLE 锁竞争面）。静默点双走查（S-5a
# integrity_check 契约）：风暴前 + join 后均 Ok(0) + used_count==0
# （残留态/UAF = 竞态真病灶面）。断言面同相 6（n==320 三面钉）。

field_wait
rotate_log   # F-A12 同款：相 7 换档
echo "smoke-smp: QEMU 启动（-smp 2，相 7 HT 风暴相：fw_cfg ht gate + bare）"
"$QEMU" -machine virt -cpu cortex-a72 -m 128M -nographic -smp 2 -kernel "$KERNEL" \
  -fw_cfg name=opt/berry/ht,string=1 \
  < /dev/null > "$LOG" 2>&1 &
QEMU_PID=$!

tc=$(date +%s)
while ! grep -q 'HT ok n=' "$LOG"; do
  kill -0 "$QEMU_PID" 2>/dev/null || fail "QEMU 在 HT 轮询阶段退出"
  kernel_panic_check "HT 阶段 guest panic（断言炸——读 panic 自报名行）"
  dpg_degrade_check "HT 阶段 guest panic（断言炸——读 panic 自报名行）"
  [ $(( $(date +%s) - tc )) -gt "$DEADLINE_STORM" ] \
    && fail "HT ok ${DEADLINE_STORM}s 未出（查 HT gate on 是否在席；风暴前后走查炸则有 panic 行——残留态/UAF 面）"
  sleep 2
done
kernel_panic_check "HT 相 guest panic"
dpg_degrade_check "HT 相 guest panic"
grep -q 'HT gate on' "$LOG" \
  || fail "HT gate on 自证行缺失（门未过——查 fw_cfg 注入与 smp_active 面）"
ht_line=$(grep 'HT ok n=' "$LOG" | tail -1)
echo "smoke-smp: ${ht_line}"
ht_n=$(echo "$ht_line" | grep -o 'n=[0-9]*' | cut -d= -f2)
[ -n "$ht_n" ] && [ "$ht_n" -eq 320 ] \
  || fail "HT n=${ht_n:-缺} != 320（风暴轮数不齐——guest assert 行带 errs/dones 定位）"

# S-3c c-2c KL 争用观测（非门禁）：每相末条金丝雀 kl=（C20 收缩前后对照基线）。
# 门控相（4-12）常缺 = 设计内：canary 行按金丝雀时间节流 CANARY_PERIOD=15s vct 打印（探针族退役刀 2026-11-19 起换计数节流——与切换率解耦，慢机必在）
# 倍数时打行——门控压测相本核槽切换 <10000 无行可取（S-5f 相 8 留档串口
# 全程 0 行 canary 实证系旧 100 档期证据）；观测面非门禁，缺 ≠ 断链。
kl_last=$(grep -o ' kl=[0-9]*' "$LOG" | tail -1 | cut -d= -f2)
echo "smoke-smp: 相 7 KL 争用观测（非门禁）：kl=${kl_last:-缺(本核槽<10000)}"

kernel_panic_check "相 7 guest panic"
dpg_degrade_check "相 7 guest panic"
kill "$QEMU_PID" 2>/dev/null
wait "$QEMU_PID" 2>/dev/null
QEMU_PID=""

# ============ 相 8：PP ping-pong 压测（S-5c；gated bare 第八 boot） ============
# fw_cfg `opt/berry/pp` 门控（相 6/7 同款）：spawn task_pp——单进程双线程
# 对打（root A 家核 + B 写者钉到对核〔舰队放置目标〕，模板 __user_pp arg 分流）。A 建
# channel 两端点、端点 1 经 data 窗口中继 B 窗，N=320 轮严格交替
# send/recv——双向序号逐轮验（零丢失/零乱序/零重复对账）。无 go-flag/
# 二次放行：断言面 = 窗口槽值（master 持 data VMO handle——drain 洗不掉）
# 。断言面 = a==b==320（三面钉：模板 movz #0x140 / PP_ROUNDS / 本行）。

field_wait
rotate_log   # F-A12 同款：相 8 换档
echo "smoke-smp: QEMU 启动（-smp 2，相 8 PP ping-pong 相：fw_cfg pp gate + bare）"
"$QEMU" -machine virt -cpu cortex-a72 -m 128M -nographic -smp 2 -kernel "$KERNEL" \
  -fw_cfg name=opt/berry/pp,string=1 \
  < /dev/null > "$LOG" 2>&1 &
QEMU_PID=$!

tc=$(date +%s)
while ! grep -q 'PP ok a=' "$LOG"; do
  kill -0 "$QEMU_PID" 2>/dev/null || fail "QEMU 在 PP 轮询阶段退出"
  kernel_panic_check "PP 阶段 guest panic（断言炸——读 panic 自报名行）"
  dpg_degrade_check "PP 阶段 guest panic（断言炸——读 panic 自报名行）"
  [ $(( $(date +%s) - tc )) -gt "$DEADLINE_STORM" ] \
    && fail "PP ok ${DEADLINE_STORM}s 未出（查 PP gate on 是否在席；序号对账炸则有 errs 早断/panic 行）"
  sleep 2
done
kernel_panic_check "PP 相 guest panic"
dpg_degrade_check "PP 相 guest panic"
grep -q 'PP gate on' "$LOG" \
  || fail "PP gate on 自证行缺失（门未过——查 fw_cfg 注入与 smp_active 面）"
pp_line=$(grep 'PP ok a=' "$LOG" | tail -1)
echo "smoke-smp: ${pp_line}"
pp_a=$(echo "$pp_line" | grep -o 'a=[0-9]*' | cut -d= -f2)
pp_b=$(echo "$pp_line" | grep -o 'b=[0-9]*' | cut -d= -f2)
{ [ -n "$pp_a" ] && [ "$pp_a" -eq 320 ] && [ -n "$pp_b" ] && [ "$pp_b" -eq 320 ]; } \
  || fail "PP a=${pp_a:-缺} b=${pp_b:-缺} != 320/320（对打轮数不齐——guest assert 行带 errs/单面缺轮定位）"

# S-3c c-2c KL 争用观测（非门禁）：每相末条金丝雀 kl=（C20 收缩前后对照基线）。
# 门控相（4-12）常缺 = 设计内：canary 行按金丝雀时间节流 CANARY_PERIOD=15s vct 打印（探针族退役刀 2026-11-19 起换计数节流——与切换率解耦，慢机必在）
# 倍数时打行——门控压测相本核槽切换 <10000 无行可取（S-5f 相 8 留档串口
# 全程 0 行 canary 实证系旧 100 档期证据）；观测面非门禁，缺 ≠ 断链。
kl_last=$(grep -o ' kl=[0-9]*' "$LOG" | tail -1 | cut -d= -f2)
echo "smoke-smp: 相 8 KL 争用观测（非门禁）：kl=${kl_last:-缺(本核槽<10000)}"

kernel_panic_check "相 8 guest panic"
dpg_degrade_check "相 8 guest panic"
kill "$QEMU_PID" 2>/dev/null
wait "$QEMU_PID" 2>/dev/null
QEMU_PID=""

# ============ 相 9：TLDUEL 对飞自解确定性验证（九刀遗漏审计清偿 F0-3 观测面；gated bare 第九 boot） ============
# fw_cfg `opt/berry/tlbduel` 门控（前相同款机制）：spawn task_tlduel——root
# 家核关中断后经一次性令牌 + SGI 戳请副核入场。副核半边不是任务而是
# secondary_main park 环顶的臂体：调度器结构性不让内核任务上副核（放置路由
# 对内核任务恒 CPU0 + 副核出选只收 pinned 用户任务 + 偷取过滤 ttbr0!=0），
# EL0 写者又调不到 broadcast/sched_exit_check。两核各按序：关中断就位
#（READY 互见）→ broadcast（WAIT 互见）→ sched_exit_check 进等待环（入环
# 会合放行）。此刻两核都在关中断下等对方回执、互收不到 SGI #2——没有 F0-3
# 自解即双双停在 wait_pending 的 4 亿圈探针上 panic（回执等待楔死）；有则
# 各自就地自解放行。本臂不改页表（只借广播机制构造对飞）。
# 断言面 = gate 自证行 + ok 行恰一次 + self 之和 ≥1 且 duel 之和 ≥1（判下限
# 不判等值——计数按核不按任务；入环会合在位时实测应恒为 self=1,1 duel=1,1，
# tx=2 acks=1,1）+ 零「回执等待楔死」+ 零 panic。变异标定（一次性验收步，
# 不入常驻）：注掉 tlbshoot.rs wait_pending 的 REQ_PENDING 自解分支重跑，
# 本相应红在楔死 panic——证明本相真踩在对飞面上而不是被 IRQ 收端路代收。

field_wait
rotate_log   # F-A12 同款：相 9 换档
echo "smoke-smp: QEMU 启动（-smp 2，相 9 TLDUEL 对飞相：fw_cfg tlbduel gate + bare）"
"$QEMU" -machine virt -cpu cortex-a72 -m 128M -nographic -smp 2 -kernel "$KERNEL" \
  -fw_cfg name=opt/berry/tlbduel,string=1 \
  < /dev/null > "$LOG" 2>&1 &
QEMU_PID=$!

tc=$(date +%s)
while ! grep -q 'TLDUEL ok self=' "$LOG"; do
  kill -0 "$QEMU_PID" 2>/dev/null || fail "QEMU 在 TLDUEL 轮询阶段退出"
  # 对飞楔死是关中断自旋——QEMU 不退出、ok 行不出；panic 行一出即红，不烧帽。
  kernel_panic_check "TLDUEL 阶段 guest panic（对飞楔死/握手超时——读 panic 自报名行）"
  dpg_degrade_check "TLDUEL 阶段 guest panic（对飞楔死/握手超时——读 panic 自报名行）"
  [ $(( $(date +%s) - tc )) -gt "$DEADLINE_STORM" ] \
    && fail "TLDUEL ok ${DEADLINE_STORM}s 未出（查 TLDUEL gate on 是否在席；对飞臂断言炸则有 panic 行）"
  sleep 2
done
grep -q 'TLDUEL gate on' "$LOG" \
  || fail "TLDUEL gate on 自证行缺失（门未过——查 fw_cfg 注入与 smp_active 面）"
n=$(grep -c 'TLDUEL ok self=' "$LOG" || true)
[ "$n" -eq 1 ] || fail "TLDUEL ok 非恰一次（n=${n}）——root 重复打标或臂体重入"
tlduel_line=$(grep 'TLDUEL ok self=' "$LOG" | tail -1)
echo "smoke-smp: ${tlduel_line}"
# self=a,b / duel=c,d → 各取两数之和。先验四个数元：字段畸形若落进算术
# 展开，bash 算术错会绕过 fail() 直接静默退脚本（无全尸无尾注）。
tlduel_self=$(echo "$tlduel_line" | grep -o 'self=[0-9]*,[0-9]*' | cut -d= -f2)
tlduel_duel=$(echo "$tlduel_line" | grep -o 'duel=[0-9]*,[0-9]*' | cut -d= -f2)
for v in "${tlduel_self%,*}" "${tlduel_self#*,}" "${tlduel_duel%,*}" "${tlduel_duel#*,}"; do
  case "$v" in
    ''|*[!0-9]*) fail "TLDUEL ok 行 self/duel 字段畸形（self=${tlduel_self:-缺} duel=${tlduel_duel:-缺}）：${tlduel_line}" ;;
  esac
done
tlduel_self_sum=$(( ${tlduel_self%,*} + ${tlduel_self#*,} ))
tlduel_duel_sum=$(( ${tlduel_duel%,*} + ${tlduel_duel#*,} ))
[ "$tlduel_self_sum" -ge 1 ] \
  || fail "TLDUEL self 之和 ${tlduel_self_sum} < 1（对飞已放行但自解分支零计数——计数点被旁路）：${tlduel_line}"
[ "$tlduel_duel_sum" -ge 1 ] \
  || fail "TLDUEL duel 之和 ${tlduel_duel_sum} < 1（两核未同时在等待环内自解——握手序或会合闩破损）：${tlduel_line}"
grep -q '回执等待楔死' "$LOG" \
  && fail "TLDUEL 相出现回执等待楔死（F0-3 自解未生效——两核关中断互等未放行）：$(grep '回执等待楔死' "$LOG" | tail -1)"
kernel_panic_check "TLDUEL 相 guest panic"
dpg_degrade_check "TLDUEL 相 guest panic"
reclaim_overflow_check "TLDUEL 相"

# S-3c c-2c KL 争用观测（非门禁）：每相末条金丝雀 kl=（C20 收缩前后对照基线）。
# 门控相（4-12）常缺 = 设计内：canary 行按金丝雀时间节流 CANARY_PERIOD=15s vct 打印（探针族退役刀 2026-11-19 起换计数节流——与切换率解耦，慢机必在）
# 倍数时打行——门控压测相本核槽切换 <10000 无行可取（S-5f 相 8 留档串口
# 全程 0 行 canary 实证系旧 100 档期证据）；观测面非门禁，缺 ≠ 断链。
kl_last=$(grep -o ' kl=[0-9]*' "$LOG" | tail -1 | cut -d= -f2)
echo "smoke-smp: 相 9 KL 争用观测（非门禁）：kl=${kl_last:-缺(本核槽<10000)}"

kill "$QEMU_PID" 2>/dev/null
wait "$QEMU_PID" 2>/dev/null
QEMU_PID=""

# ============ 相 10：PTCHURN 页表帧 churn（九刀遗漏审计清偿；gated bare 第十 boot） ============
# fw_cfg `opt/berry/ptchurn` 门控（前相同款机制）：boot 期打 `PTCHURN gate on`
# 后调 kernel/src/ktest.rs `ptchurn_smp_arm`（臂体与产物行归 ktest 侧——本
# 脚本只消费行格式：成功行 `PTCHURN ok … leak=<带符号十进制数>`，失败行
# `PTCHURN FAIL …`）。断言面 = gate 自证行 + ok 行恰一次 + leak 在 ±
# PTCHURN_LEAK_BAND 带内 + 零 `PTCHURN FAIL` + 零 panic。带内判不判等值：
# 相 10 的裸靴带完整演示面，常驻面在终账窗内有单向净增减（ktest.rs
# PTCHURN 头注「帧断言的静默窗前提」）；带值单源在 ktest 侧
# （`PTCHURN_LEAK_BAND`），本段常量与之对读。
# 行格式契约：ok 行须含 ` leak=<带符号十进制数>` 字段——ktest 侧实现与本段
# 对读；字段改名或缺席时本相红在「leak 字段畸形」，不是 guest 缺陷。

field_wait
rotate_log   # F-A12 同款：相 10 换档
echo "smoke-smp: QEMU 启动（-smp 2，相 10 PTCHURN 相：fw_cfg ptchurn gate + bare）"
"$QEMU" -machine virt -cpu cortex-a72 -m 128M -nographic -smp 2 -kernel "$KERNEL" \
  -fw_cfg name=opt/berry/ptchurn,string=1 \
  < /dev/null > "$LOG" 2>&1 &
QEMU_PID=$!

tc=$(date +%s)
while ! grep -q 'PTCHURN ok' "$LOG"; do
  kill -0 "$QEMU_PID" 2>/dev/null || fail "QEMU 在 PTCHURN 轮询阶段退出"
  kernel_panic_check "PTCHURN 阶段 guest panic（臂断言炸——读 panic 自报名行）"
  dpg_degrade_check "PTCHURN 阶段 guest panic（臂断言炸——读 panic 自报名行）"
  grep -q 'PTCHURN FAIL' "$LOG" \
    && fail "PTCHURN 臂自报 FAIL：$(grep 'PTCHURN FAIL' "$LOG" | tail -1)"
  [ $(( $(date +%s) - tc )) -gt "$DEADLINE_STORM" ] \
    && fail "PTCHURN ok ${DEADLINE_STORM}s 未出（查 PTCHURN gate on 是否在席；臂断言炸则有 panic 或 PTCHURN FAIL 行）"
  sleep 2
done
grep -q 'PTCHURN gate on' "$LOG" \
  || fail "PTCHURN gate on 自证行缺失（门未过——查 fw_cfg 注入与 smp_active 面）"
n=$(grep -c 'PTCHURN ok' "$LOG" || true)
[ "$n" -eq 1 ] || fail "PTCHURN ok 非恰一次（n=${n}）——臂重复打标或重入"
ptchurn_line=$(grep 'PTCHURN ok' "$LOG" | tail -1)
echo "smoke-smp: ${ptchurn_line}"
ptchurn_leak=$(echo "$ptchurn_line" | tr ' \t\r' '\n\n\n' | grep -x 'leak=-\{0,1\}[0-9]\{1,\}' | head -1 | cut -d= -f2)
# 终账帧差带宽（帧）：与 kernel/src/ktest.rs `PTCHURN_LEAK_BAND` 同值。
PTCHURN_LEAK_BAND=5
# 字段先验形再进算术（相 9 TLDUEL 段同款防线）：畸形值若直接进 `[ … -gt … ]`，
# 报错分支的退出码是 2，会被当成「未越带」——带判落到 PASS（fail-open）。
case "$ptchurn_leak" in
  [0-9]*|-*) ;;
  *)
    fail "PTCHURN ok 行缺 leak= 字段（leak=${ptchurn_leak:-缺}）——对照 ktest 侧行格式：${ptchurn_line}" ;;
esac
case "${ptchurn_leak#-}" in
  ''|*[!0-9]*)
    fail "PTCHURN ok 行 leak= 字段畸形（leak=${ptchurn_leak}）——对照 ktest 侧行格式：${ptchurn_line}" ;;
esac
if [ "${#ptchurn_leak}" -gt 10 ] || [ "${ptchurn_leak#-}" -gt "$PTCHURN_LEAK_BAND" ]; then
  fail "PTCHURN leak=${ptchurn_leak} 越过 ±${PTCHURN_LEAK_BAND} 带（页表帧 churn 终账有帧未还或多还）——对照 ktest 侧行格式与带值：${ptchurn_line}"
fi
grep -q 'PTCHURN FAIL' "$LOG" \
  && fail "PTCHURN 臂自报 FAIL：$(grep 'PTCHURN FAIL' "$LOG" | tail -1)"
kernel_panic_check "PTCHURN 相 guest panic"
dpg_degrade_check "PTCHURN 相 guest panic"
reclaim_overflow_check "PTCHURN 相"

# S-3c c-2c KL 争用观测（非门禁）：每相末条金丝雀 kl=（C20 收缩前后对照基线）。
# 门控相（4-12）常缺 = 设计内：canary 行按金丝雀时间节流 CANARY_PERIOD=15s vct 打印（探针族退役刀 2026-11-19 起换计数节流——与切换率解耦，慢机必在）
# 倍数时打行——门控压测相本核槽切换 <10000 无行可取（S-5f 相 8 留档串口
# 全程 0 行 canary 实证系旧 100 档期证据）；观测面非门禁，缺 ≠ 断链。
kl_last=$(grep -o ' kl=[0-9]*' "$LOG" | tail -1 | cut -d= -f2)
echo "smoke-smp: 相 10 KL 争用观测（非门禁）：kl=${kl_last:-缺(本核槽<10000)}"

kill "$QEMU_PID" 2>/dev/null
wait "$QEMU_PID" 2>/dev/null
QEMU_PID=""

# ============ 相 11：副核回收让点与跨核入槽相（回收排水刀；gated bare 第十一 boot） ============
# fw_cfg `opt/berry/reapsmp` 门控（相 6 到 10 同款机制）：boot 期武装 reapsmp 探针，两幕——
# 第一幕：副核挂一枚不阻塞的忙任务并在其上压队触发回收让点；第二幕：驱动任务在
# CPU0 上把一批家核为副核的占位任务压进 REAPQ。打 `REAPSMP gate on` 自证行，收尾
# 打判决行 `REAPSMP ok park=<差值> iters=<圈数> xlen=<落槽数> xkick=<踢数> xus=<微秒> xsgi=<到达数>`
# 或 `REAPSMP FAIL …`。断言面 = gate 自证行 + ok 行恰一次 + park=0（观察窗内副核
# park 计数零增量：回收让点后带着环上 Ready 任务的副核回环顶重查，不落 park 睡到
# 下一次中断）+ xlen 不小于 8（这一批落进副核槽的枚数下界——槽长度增量加副核累计
# 排水增量，与副核何时排水无关；家核为副核的条目落进了副核槽）+ xkick 不小于 16
# （压队窗内进踢的支的次数——按目的核的发送计数；目标核、SGI 号与栅不在判据内）；
# ok 行本身还要求两秒帽内副核把压队后留在槽里的条目排完——没排到打的是 FAIL xdrain；
# `xsgi=` 是压队之后 SGI 到达数的证据面，不作判据；踢的必要性没有判据（要静场靴）；
# FAIL 行与 KERNEL PANIC 一出即红，不等帽。
# 探针让路：驱动任务进第二幕之前先等开机验收链走完（`INTENT_CHAIN_DONE`）——第二幕的
# 沉降与排水轮询要在 CPU0 上空转，不压还没走完的链；第一幕的轮询是阻塞睡，副核的忙任务
# 只压副核。

field_wait
rotate_log   # F-A12 同款：相 11 换档
echo "smoke-smp: QEMU 启动（-smp 2，相 11 副核回收让点与跨核入槽相：fw_cfg reapsmp gate + bare）"
"$QEMU" -machine virt -cpu cortex-a72 -m 128M -nographic -smp 2 -kernel "$KERNEL" \
  -fw_cfg name=opt/berry/reapsmp,string=1 \
  < /dev/null > "$LOG" 2>&1 &
QEMU_PID=$!

tc=$(date +%s)   # F-A7 帽序②同款：锚点在 QEMU 起后起算
while ! grep -qE "REAPSMP (ok|FAIL)" "$LOG"; do
  kill -0 "$QEMU_PID" 2>/dev/null || fail "QEMU 在 REAPSMP 轮询阶段退出"
  # 副核握手反向快败（poll_markers 同款两行）：本相的被测面全在副核，握手自报
  # FAIL 或被跳过时不等帽——门控行与判决行结构性不会来。
  grep -q "SMP: FAIL" "$LOG" && fail "SMP 握手自报 FAIL（相 11）：$(grep 'SMP: FAIL' "$LOG" | tail -1)"
  grep -q "SMP: skip" "$LOG" && fail "SMP 被跳过（相 11——错机型/错旗？）：$(grep 'SMP: skip' "$LOG" | tail -1)"
  kernel_panic_check "REAPSMP 轮询阶段 guest panic"
  dpg_degrade_check "REAPSMP 轮询阶段 guest panic"
  [ $(( $(date +%s) - tc )) -gt "$DEADLINE_STORM" ] \
    && fail "REAPSMP 判决行 ${DEADLINE_STORM}s 未出（查 boot 期 REAPSMP gate on 是否在席；探针断言炸则有 panic 行）"
  sleep 2
done
grep -q 'REAPSMP gate on' "$LOG" \
  || fail "REAPSMP gate on 自证行缺失（门未过——查 fw_cfg 注入与 smp_active 面）"
grep -aqF 'REAPSMP FAIL' "$LOG" \
  && fail "相 11 探针判不过：$(grep -a 'REAPSMP FAIL' "$LOG" | tail -1)——park 行 = 副核回收让点后落 park、环上 Ready 任务睡到下一次中断；xlen 行 = 条目没按家核入槽（own 大 = 整批留在本核槽）；xkick 行 = 跨核压队没进踢的支；xdrain 行 = 家核没排到这批条目"
reapsmp_n=$(grep -acF 'REAPSMP ok' "$LOG" || true)
[ "$reapsmp_n" -eq 1 ] \
  || fail "REAPSMP ok 非恰一次（n=${reapsmp_n}）——探针重复 spawn 或判决段重入"
reapsmp_line=$(grep -a 'REAPSMP ok' "$LOG" | tail -1)
echo "smoke-smp: ${reapsmp_line}"
# 字段先验形再进算术（相 10 PTCHURN 段同款防线）：畸形值若直接进 `[ … -eq … ]`，
# 报错分支的退出码是 2，会被当成「值合格」——判据落到 PASS（fail-open）。
reapsmp_field() { echo "$reapsmp_line" | tr ' \t\r' '\n\n\n' | grep -x "$1=-\{0,1\}[0-9]\{1,\}" | head -1 | cut -d= -f2; }
for fld in park iters xlen xkick xus xsgi; do
  case "$(reapsmp_field "$fld")" in
    ''|*[!0-9]*) fail "REAPSMP ok 行缺 ${fld}= 字段或字段畸形（判决行与断言面漂移）：${reapsmp_line}" ;;
  esac
done
reapsmp_park=$(reapsmp_field park)
[ "$reapsmp_park" -eq 0 ] \
  || fail "REAPSMP park=${reapsmp_park} != 0（观察窗内副核 park 计数有增量——回收让点后副核落 park，环上 Ready 任务睡到下一次投向副核的中断；查 park 环对回收让点的承接）"
reapsmp_xlen=$(reapsmp_field xlen)
[ "$reapsmp_xlen" -ge 8 ] \
  || fail "REAPSMP xlen=${reapsmp_xlen} 不足 8（这一批落进副核槽的枚数下界不到一批的大半——条目没按家核落进副核槽）"
reapsmp_xkick=$(reapsmp_field xkick)
[ "$reapsmp_xkick" -ge 16 ] \
  || fail "REAPSMP xkick=${reapsmp_xkick} 不足 16（压队窗内进踢的支的次数不到一批——跨核压队没发随行的踢，深 park 的家核不会被叫醒排水；目标核没有判据）"
kernel_panic_check "REAPSMP 相 guest panic"
dpg_degrade_check "REAPSMP 相 guest panic"
reclaim_overflow_check "REAPSMP 相"

# S-3c c-2c KL 争用观测（非门禁）：每相末条金丝雀 kl=（C20 收缩前后对照基线）。
kl_last=$(grep -o ' kl=[0-9]*' "$LOG" | tail -1 | cut -d= -f2)
echo "smoke-smp: 相 11 KL 争用观测（非门禁）：kl=${kl_last:-缺(本核槽<10000)}"

kill "$QEMU_PID" 2>/dev/null
wait "$QEMU_PID" 2>/dev/null
QEMU_PID=""

# ============ 相 12：多核延杀相（延杀刀；gated bare 第十二 boot） ============
# fw_cfg `opt/berry/term` 门控（相 11 同款机制）：驱动任务在 CPU0 上依次走——内核任务自标
# 六形（系统调用返回边界两种到达态、阻塞入口两种锁类、tick、自退链消费——三个消费点
# 各一枚确定性样本）、对核收割（带冻结位的占位盒挂副核环、打标、发踢，副核闲窗收走）、
# 忙舰队群杀加 terminating 门、冻结舰队群杀、整进程退出（`process_exit` 把自己的码传给
# 延杀的兄弟）、让出舰队群杀（自旋后 `thread_yield` 的写者被标之后让出即离核，须被收割
# 而不是以 Running 留环卡死）。打 `TERM gate on` 自证行，收尾打判决行
# `TERM ok k=6 d1=<n> d2=<n> d3=<n> d4=<n> svc=<n> tick=<n> blk=<n> h0=<n> h1=<n> k1=<n> st=<n> k3dt=<n> yp=<n> pts=<六字母>`
# 或 `TERM FAIL <形> <细节>`。断言面 = gate 自证行 + ok 行恰一次（ok 行本身要求六形
# 全过、对核收割到且排掉、四支舰队都等到 TERMINATED、退出码为首因码、全局待办数
# 回零，且 terminate 一返就查得到退出码——返回面同步）+ `k=` 恰为 6 + `d1=` 到 `d4=`
# 都不小于 1（四支舰队的对核线程确实走了延杀消费）+ `k1=` 不小于 1（发往对核的那一发踢）；`svc=` `tick=` `blk=` `h0=` `h1=`
# 只作证据（哪条消费点接过活）；FAIL 行与 KERNEL PANIC 一出即
# 红，不等帽。
# 探针让路：驱动任务先等开机验收链走完（`INTENT_CHAIN_DONE`——同相 11）；它的等待
# 与两支舰队的铺开是阻塞睡或用户态忙转，压不到还没走完的链。
# 本相日志里另有一行 `TERM: killed '<名>'`——开机链自己的 process_terminate 观测行
# （既有），前缀与判决行不同（判决行是 `TERM ok` / `TERM FAIL`），不在判据里。

field_wait
rotate_log   # F-A12 同款：相 12 换档
echo "smoke-smp: QEMU 启动（-smp 2，相 12 多核延杀相：fw_cfg term gate + bare）"
"$QEMU" -machine virt -cpu cortex-a72 -m 128M -nographic -smp 2 -kernel "$KERNEL" \
  -fw_cfg name=opt/berry/term,string=1 \
  < /dev/null > "$LOG" 2>&1 &
QEMU_PID=$!

tc=$(date +%s)   # F-A7 帽序②同款：锚点在 QEMU 起后起算
while ! grep -qE "TERM (ok|FAIL)" "$LOG"; do
  kill -0 "$QEMU_PID" 2>/dev/null || fail "QEMU 在 TERM 轮询阶段退出"
  # 副核握手反向快败（poll_markers 同款两行）：本相的被测面全在副核，握手自报
  # FAIL 或被跳过时不等帽——门控行与判决行结构性不会来。
  grep -q "SMP: FAIL" "$LOG" && fail "SMP 握手自报 FAIL（相 12）：$(grep 'SMP: FAIL' "$LOG" | tail -1)"
  grep -q "SMP: skip" "$LOG" && fail "SMP 被跳过（相 12——错机型/错旗？）：$(grep 'SMP: skip' "$LOG" | tail -1)"
  kernel_panic_check "TERM 轮询阶段 guest panic"
  dpg_degrade_check "TERM 轮询阶段 guest panic"
  [ $(( $(date +%s) - tc )) -gt "$DEADLINE_TERM" ] \
    && fail "TERM 判决行 ${DEADLINE_TERM}s 未出（查 boot 期 TERM gate on 是否在席；探针断言炸则有 panic 行）"
  sleep 2
done
grep -q 'TERM gate on' "$LOG" \
  || fail "TERM gate on 自证行缺失（门未过——查 fw_cfg 注入与 smp_active 面）"
grep -aqF 'TERM FAIL' "$LOG" \
  && fail "相 12 探针判不过：$(grep -a 'TERM FAIL' "$LOG" | tail -1)——形名指哪一段：K1/K1b/K2a/K2b/K3/K5 = 内核任务自标的六形之一没开火；K4 = 副核闲窗没收走带标者或没排掉；S1 = 忙舰队群杀（对核线程没被标或没被消费、terminating 门、退出码）；S2 = 冻结舰队群杀；S3 = 整进程退出（对核写者没被标或没被消费、退出码不是 77）；S4 = 让出舰队群杀（正在跑的带标写者让出之后卡死——让出臂没让它回 Ready）；post = 收尾时偷取无归属窗槽没清；pre = 开跑前已有在册待办"
term_n=$(grep -acF 'TERM ok' "$LOG" || true)
[ "$term_n" -eq 1 ] \
  || fail "TERM ok 非恰一次（n=${term_n}）——探针重复 spawn 或判决段重入"
term_line=$(grep -a 'TERM ok' "$LOG" | tail -1)
echo "smoke-smp: ${term_line}"
# 字段先验形再进算术（相 11 同款防线）：畸形值若直接进 `[ … -eq … ]`，报错分支的
# 退出码是 2，会被当成「值合格」——判据落到 PASS（fail-open）。
term_field() { echo "$term_line" | tr ' \t\r' '\n\n\n' | grep -x "$1=-\{0,1\}[0-9]\{1,\}" | head -1 | cut -d= -f2; }
for fld in k d1 d2 d3 d4 svc tick blk h0 h1 k1 st; do
  case "$(term_field "$fld")" in
    ''|*[!0-9]*) fail "TERM ok 行缺 ${fld}= 字段或字段畸形（判决行与断言面漂移）：${term_line}" ;;
  esac
done
term_k=$(term_field k)
[ "$term_k" -eq 6 ] \
  || fail "TERM k=${term_k} != 6（内核任务自标六形没有全过——探针在不过的形上已打过 FAIL 行，这一条兜判决行自相矛盾）"
term_d1=$(term_field d1)
term_d2=$(term_field d2)
term_d3=$(term_field d3)
term_d4=$(term_field d4)
[ "$term_d1" -ge 1 ] && [ "$term_d2" -ge 1 ] && [ "$term_d3" -ge 1 ] && [ "$term_d4" -ge 1 ] \
  || fail "TERM d1=${term_d1} d2=${term_d2} d3=${term_d3} d4=${term_d4}（须都不小于 1——四支舰队的对核线程各自至少一枚走了延杀消费；为 0 = 对核环上没被标记或没被消费）"
term_k1=$(term_field k1)
[ "$term_k1" -ge 1 ] \
  || fail "TERM k1=${term_k1}（发往对核的延杀踢数为 0——标记之后没叫醒对核，深 park 的对核不会来收割）"
kernel_panic_check "TERM 相 guest panic"
dpg_degrade_check "TERM 相 guest panic"
reclaim_overflow_check "TERM 相"

# S-3c c-2c KL 争用观测（非门禁）：每相末条金丝雀 kl=（C20 收缩前后对照基线）。
# 门控相（4-12）常缺 = 设计内：canary 行按金丝雀时间节流 CANARY_PERIOD=15s vct 打印（探针族退役刀 2026-11-19 起换计数节流——与切换率解耦，慢机必在）
# 倍数时打行——门控压测相本核槽切换 <10000 无行可取（S-5f 相 8 留档串口
# 全程 0 行 canary 实证系旧 100 档期证据）；观测面非门禁，缺 ≠ 断链。
kl_last=$(grep -o ' kl=[0-9]*' "$LOG" | tail -1 | cut -d= -f2)
echo "smoke-smp: 相 12 KL 争用观测（非门禁）：kl=${kl_last:-缺(本核槽<10000)}"

kill "$QEMU_PID" 2>/dev/null
wait "$QEMU_PID" 2>/dev/null
QEMU_PID=""

echo "smoke-smp: PASS（十二相：相 1/2 boot 执法面 = SMP ok ncores=2 各恰一次 + SGI ok 各恰一次（S-3a IPI 收讫链）+ SGI2 ok 各恰一次（S-4 TLB shootdown 回执链）+ banner 形态 + ident 非 nogit（G-ver-2 §3/§6，相 1——smoke.sh 同正则）+ 裸相 ${#MARKERS[@]} + rootfs 相 ${#ROOTFS_MARKERS[@]} 标记 + PAR d1 活证 + 金丝雀严格递增；相 3 专项门 = LB c0=0/c1≥${LB_TICK_TH}/n=4 三硬门（S-3b 副核得货活证）；相 4 专项门 = ASIDR gate on + n≥1（S-4 4-3 回卷 quiesce 回执链）；相 5 专项门 = TLBS gate on + n=10（S-4 4-4 canary 压测双轮 decommit/Drop——stale TLB 被 SGI #2 广播打掉的十命中活证）；相 6 专项门 = ALLOC gate on + n=320（S-5b 双核 EL0 分配器 churn——水位恒等 + 双核 sw 参与证）；相 7 专项门 = HT gate on + n=320（S-5b 双核 handle 表风暴——静默点双走查 Ok(0)）；相 8 专项门 = PP gate on + a=320/b=320（S-5c 双核 channel ping-pong——单进程双线程对打 + 序号零丢失对账）；相 9 专项门 = TLDUEL gate on + ok 恰一次 + self 和≥1/duel 和≥1 + 零回执等待楔死（F0-3 对飞自解确定性验证——双核关中断互等 + 计数器观测）；相 10 专项门 = PTCHURN gate on + ok 恰一次 + leak 在 ±${PTCHURN_LEAK_BAND} 帧带内 + 零 PTCHURN FAIL（页表帧 churn SMP 面）；相 11 专项门 = REAPSMP gate on + ok 恰一次 + park=0/xlen≥8/xkick≥16（回收排水刀的副核回收让点与杀链条目按家核入槽）；相 12 专项门 = TERM gate on + ok 恰一次 + k=6/d1≥1/d2≥1/d3≥1/d4≥1/k1≥1（多核延杀：对核环上被标记的线程在它自己的核上死掉）——恰一次/金丝雀执法不跨相 3-12 boot）"
