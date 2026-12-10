#!/usr/bin/env bash
# BerryOS boot 门控探针跑架——ktest 盖不到、也不进主冒烟的五枚一次性自证
#（kernel/src/main.rs 的 ENTRYCHK_PROBE_NAME、kernel/src/dpg.rs 的 wdprobe_run
# 头注、arch/aarch64/src/timer.rs 的 resolve_freq 与 freq_fatal、kernel/src/
# main.rs 的取频 boot 块是语义权威，本脚本只负责起靴与断言）：
#
#   entrychk（审计小刀 K1/K2/K5 验收）：`demo-face=off`、`noktest` 与
#     `opt/berry/entrychk` 同靴。内核经真 SVC 链起三个 EL0 样本——入口不可
#     映射的任务退出码须等于 FAULT_EXIT_CODE、入口寄存器 x6..x18 与 x30 全
#     零、以 vDSO 数据页（EL0 只读页）为源缓冲的 vmo_write 须放行。demo-face
#     必须关：探针多杀一个 EL0 任务，演示舰队在时 G1.5 watchdog 的杀数断言
#     会 panic（内核侧也执法：没关时不起探针）。noktest 隔离 ktest 自身的
#     时序断言，探针靴只断探针。
#   wdprobe（审计小刀 K9/K10 验收）：`opt/berry/wdprobe` 单键。dpg_press 改跑
#     两个到时臂——pager 供给但不唤（到时醒重验页在：Warn 行后续行）、扣住
#     pager（到时仍缺页 → 错误行 + fatal, halt = 预期终点，整靴停机）。约两个
#     看门狗时限。不带 noktest：dpg_press 是探针宿主，noktest 门下不出场。
#   zerofreq（审计小刀第二批——CNTFRQ 零值守卫验收）：`opt/berry/zerofreq` 与
#     `noktest` 同靴。boot 一开头的取频块把 HAL 的寄存器读数按 0 处理（自证行
#     zerofreq gate on），设备树没有补值，打一行 `TIMER: CNTFRQ=0 dtb=none
#     ctl=11 -> fatal, halt` 后整靴停机——不进调度、不拉起副核。注入者是 boot
#     块、先于 ktest，与 noktest 无关；带 noktest 只为不把 ktest 的时序断言带进
#     这一靴。
#   dtbfreq（审计小刀第二批——频率契约的设备树补值一路验收）：`DTBFREQ_HZ`
#     （缺省 62400000，与 QEMU 的 CNTFRQ 同值）经 tools/dtb_set_prop.py 写进
#     QEMU virt 设备树原文的 `/timer clock-frequency`，以 fw_cfg 具名文件
#     `opt/berry/dtb` 递送（`-kernel` ELF 路的入口 x0 恒 0，`-dtb` 交回也不给
#     x0——设备树改走 rootfs 同款通道）；`zerofreq` 与 `noktest` 同靴让寄存器
#     读数按 0。boot 一开头取到补值（自证行 `TIMER: freq=<n> src=dtb`），整靴
#     照常走完；boot 自测行 `F FAST ok` 的 ref_cyc 按在用频率换算，脚本用
#     rt_ticks 与补值重算对拍——在用的频率就是补值（精确到 Hz）。
#
#   aitk（ai_probe 探针刀验收，2026-12-04）：`opt/berry/aitk`、`demo-face=off` 与
#     `noktest` 同靴。开机演示 ai_demo 在绑定策略表之后（同一条锁窗里），立刻以「别的
#     写者」的身份再换一次表——berry-power 一类的提交平时只在开机期一慢时才撞进这个
#     窗口，探针靴把它变成每一靴必撞；探针放行之前还会以别的写者的身份再顶一次（模拟
#     berry-power 的单发提交落在窗口后段）。断：零 KERNEL PANIC；`aitk gate on` 门控
#     自证行恰一行；`ai_probe obs: policy table replaced during the bind window` 恰一行
#     （探针只观测不断）；`ai_demo obs: policy table replaced during the bind window` 恰
#     一行（演示不替别人清表、开销断言跳过）；`AITK ok` 恰一行（判的是 ⑦ 没解、探针走了
#     观测支、在位的不是演示那一代且仍绑——不钉死世代数）；`J AIDEMO ok … clamp=skipped(table
#     replaced)` 恰一行（终态行等的是它）；EL1
#     致命停机行零次。修前的树在这一靴炸在 ai_probe 的夹取断言（`main.rs` 的
#     `task_ai_probe`，实得 0）。entrychk 与本靴在 ci.yml 的 smoke 作业末尾各独立一靴。
#
# 用法：tools/boot-probes.sh entrychk|wdprobe|zerofreq|dtbfreq|aitk|all <内核 ELF>
# 内核路径必须显式给（不给缺省值——免得对着别的会话编出的内核做验收）；
# 起靴前对拍被测内核与当前树：ELF 里烙的构建标识（kernel/build.rs git_ident
# ——`git describe --tags --long` 加 dirty 位）须等于当前树的同款值，不等即拒
# （判例：13:59 那靴验收的是不含刀包的干净基线内核）；sha256、树标识与
# CARGO_TARGET_DIR 随「boot-probe: 被测内核」行落进证据。
# 四枚键（entrychk、wdprobe、zerofreq、aitk）都是「缺席零扰动」的 fw_cfg 具名键
#（tools/fwcfg-keys.toml）。断言全用状态谓词（行在或不在），不是竞速；每靴先
# 断零 KERNEL PANIC 再断各行（免得标记行在席却带着 panic 照过）；预期走完的
# 三靴（entrychk、dtbfreq、aitk）另断 EL1 致命停机行零次。都不进主 smoke：wdprobe
# 与 zerofreq 以停机收场，只手跑取证、不进 CI；entrychk 另在
# .github/workflows/ci.yml 的 smoke job 末尾作独立一靴。手跑入口是
# `just probe-entrychk`、`just probe-wdprobe`、`just probe-zerofreq` 与
# `just probe-dtbfreq` 与 `just probe-aitk`（`all` = 五枚依次）。日志落
# out/logs/boot-probe-<名>-<时间戳>.log。
set -u
export LC_ALL=C # 语区钉（2026-12-05，markers.sh 自检机查）：BSD grep/tr 在 UTF-8 语区遇串口非法字节会漏判标记或截断摘录——按字节判。

if [ $# -lt 2 ] || [ ! -f "${2}" ]; then
    echo "用法: tools/boot-probes.sh entrychk|wdprobe|zerofreq|dtbfreq|aitk|all <内核 ELF>" >&2
    exit 2
fi
KERNEL="${2}"
GIT_HEAD=$(git rev-parse --short HEAD 2>/dev/null || echo "无-git")
if ! git diff --quiet 2>/dev/null; then
    GIT_HEAD="${GIT_HEAD}-dirty"
fi
echo "boot-probe: 被测内核 ${KERNEL} sha256=$(shasum -a 256 "${KERNEL}" | cut -c1-16) 树=${GIT_HEAD} CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-<cargo 配置缺省>}"

# 构建标识对拍：与 kernel/build.rs git_ident 同源（describe --tags --long；
# `git status --porcelain` 非空即 dirty）。
TREE_ID=$(git describe --tags --long 2>/dev/null || true)
if [ -n "$(git status --porcelain 2>/dev/null)" ]; then
    TREE_ID="${TREE_ID}-dirty"
fi
KERNEL_ID=$(LC_ALL=C grep -a -o -E 'v[0-9]+\.[0-9]+\.[0-9]+-[0-9]+-g[0-9a-f]+(-dirty)?' "${KERNEL}" \
    | sort | uniq -c | sort -rn | head -1 | awk '{print $2}')
if [ "${CI:-}" = "true" ]; then
    # CI：内核由同一 job 刚从检出树编出，对拍只在本地手跑时有意义（后续步
    # 若在树里留下未跟踪件，dirty 位会与 ELF 不一致而假红）。
    echo "boot-probe: CI 环境，跳过构建标识对拍"
elif [ -z "${TREE_ID}" ]; then
    echo "boot-probe: WARN: 当前树取不到构建标识（无 git 或无 tag），跳过对拍"
elif [ "${TREE_ID}" != "${KERNEL_ID}" ]; then
    echo "boot-probe: FAIL: 被测内核不是当前树编出的——ELF 构建标识 ${KERNEL_ID:-<无>}，当前树 ${TREE_ID}（先 just build，再重跑）" >&2
    exit 2
fi

QEMU="qemu-system-aarch64"
MACH="-machine virt -cpu cortex-a72 -m 128M -nographic"
LOGDIR="out/logs"
mkdir -p "${LOGDIR}"

# 起一靴并等到终态行出现或超时。参数：探针名、超时秒、终态行正则、额外参数。
# 成功置全局 QLOG；QEMU 进程由 stop_qemu 收尾（只杀自己起的 PID）。
QPID=""
QLOG=""
wait_boot() {
    local name="$1" cap="$2" stop="$3"
    QLOG="${LOGDIR}/boot-probe-${name}-$(date +%s).log"
    ${QEMU} ${MACH} -kernel "${KERNEL}" $4 < /dev/null > "${QLOG}" 2>&1 &
    QPID=$!
    local n=0
    while [ ${n} -lt ${cap} ]; do
        if grep -q -E "${stop}" "${QLOG}"; then
            sleep 1
            return 0
        fi
        sleep 1
        n=$((n + 1))
    done
    return 1
}

stop_qemu() {
    if [ -n "${QPID}" ]; then
        kill "${QPID}" 2>/dev/null
        wait "${QPID}" 2>/dev/null
        QPID=""
    fi
}

fail() {
    echo "boot-probe ${PROBE}: FAIL: $1"
    stop_qemu
    exit 1
}

# 断言：行须在（count=恰几次；-1 = 至少一次）。
need() {
    local pat="$1" want="$2" what="$3" got
    got=$(grep -c -E "${pat}" "${QLOG}")
    if [ "${want}" = "-1" ]; then
        [ "${got}" -ge 1 ] && return 0
    else
        [ "${got}" = "${want}" ] && return 0
    fi
    echo "boot-probe ${PROBE}: FAIL: ${what}（期望 ${want} 次，实得 ${got}；日志 ${QLOG}）"
    grep -n -E "${pat}" "${QLOG}" | head -5
    stop_qemu
    exit 1
}

no_panic() {
    local got
    got=$(grep -c "KERNEL PANIC" "${QLOG}")
    if [ "${got}" != "0" ]; then
        echo "boot-probe ${PROBE}: FAIL: 探针靴出现 KERNEL PANIC（${got} 处；日志 ${QLOG}）"
        grep -n -A2 "KERNEL PANIC" "${QLOG}" | head -12
        stop_qemu
        exit 1
    fi
}

# 首个匹配行的行号（无匹配 = 0）。
line_of() {
    grep -n -E "$1" "${QLOG}" | head -1 | cut -d: -f1
}

run_entrychk() {
    PROBE=entrychk
    echo "boot-probe entrychk: 起靴（demo-face=off + noktest + entrychk）"
    # 帽 300s 只兜结构性挂死（本地 TCG 约 10s；CI 自托管 TCG 约 10× 慢）。
    if ! wait_boot entrychk 300 "ENTRYCHK ok n=3|KERNEL PANIC|fatal, halt" \
        "-fw_cfg name=opt/berry/demo-face,string=off -fw_cfg name=opt/berry/noktest,string=1 -fw_cfg name=opt/berry/entrychk,string=on"; then
        echo "boot-probe entrychk: FAIL: 300 秒内未见终态行（日志 ${QLOG}）"
        tail -n 20 "${QLOG}"
        stop_qemu
        exit 1
    fi
    no_panic
    need "fatal, halt" 0 "EL1 致命停机行（探针靴须走完）"
    need "entrychk gate on" 1 "门控自证行"
    need "ENTRYCHK ok n=3" 1 "三样本自证行"
    stop_qemu
    echo "boot-probe entrychk: PASS"
}

run_aitk() {
    PROBE=aitk
    echo "boot-probe aitk: 起靴（demo-face=off + noktest + aitk）"
    # 帽 300s 只兜结构性挂死（本地 TCG 约 10s；CI 自托管 TCG 约 10× 慢）。
    if ! wait_boot aitk 300 "J AIDEMO ok|KERNEL PANIC|fatal, halt" \
        "-fw_cfg name=opt/berry/demo-face,string=off -fw_cfg name=opt/berry/noktest,string=1 -fw_cfg name=opt/berry/aitk,string=on"; then
        echo "boot-probe aitk: FAIL: 300 秒内未见终态行（日志 ${QLOG}）"
        tail -n 20 "${QLOG}"
        stop_qemu
        exit 1
    fi
    no_panic
    need "fatal, halt" 0 "EL1 致命停机行（探针靴须走完）"
    need "aitk gate on" 1 "门控自证行"
    need "ai_probe obs: policy table replaced during the bind window" 1 "探针只观测不断的观测行"
    need "ai_demo obs: policy table replaced during the bind window" 1 "演示不替别人清表的观测行"
    need "AITK ok demo_gen=" 1 "自检行"
    # 收官行要等到整行走完再断：尾巴必须是「夹取被跳过」——写了 clamp=64 就是漏判。
    need "J AIDEMO ok: .* clamp=skipped\(table replaced\)" 1 "演示收官标记（尾巴须是 clamp=skipped(table replaced)）"
    stop_qemu
    echo "boot-probe aitk: PASS"
}

run_wdprobe() {
    PROBE=wdprobe
    echo "boot-probe wdprobe: 起靴（wdprobe 单键——预期约 70 秒后整靴 fatal, halt）"
    # 不带 noktest：dpg_press（探针宿主）在 noktest 门下不出场；同靴时内核打
    # 「wdprobe: 与 noktest 同靴」错误行——算终态行，立刻按 FAIL 报出。
    if ! wait_boot wdprobe 300 "fatal, halt|KERNEL PANIC|wdprobe: 与 noktest 同靴" \
        "-fw_cfg name=opt/berry/wdprobe,string=on"; then
        echo "boot-probe wdprobe: FAIL: 300 秒内未见终态行（日志 ${QLOG}）"
        tail -n 20 "${QLOG}"
        stop_qemu
        exit 1
    fi
    no_panic
    if grep -q -E "wdprobe: 与 noktest 同靴" "${QLOG}"; then
        fail "探针键与 noktest 同靴，探针无从跑（日志 ${QLOG}）"
    fi
    need "wdprobe gate on" 1 "门控自证行"
    need "WDPG s1 ok waited=[0-9]+" 1 "样本 1 自证行"
    need "dpg probe: pager watchdog: 到时醒而页已在.*far=0x1000 " 1 "样本 1 看门狗自愈 Warn 行（far 须是 PRESS_VA）"
    need "dpg probe: pager watchdog: 到时仍缺页.*far=0x2000 " 1 "样本 2 看门狗错误行（far 须是 PRESS_VA + 一页）"
    need "fatal, halt" 1 "样本 2 致命停机行"
    # 顺序钉：探针与 dpg_faulter 首触同一 EL1 单槽请求面——faulter 的首触
    #（DPG ok）必须先于探针的样本 1，否则钩子会截到它的请求（内核侧
    # wdprobe_run 先等 FAULTER_DONE，这里按行号复核）。
    local dpg_line s1_line
    dpg_line=$(line_of "DPG ok")
    s1_line=$(line_of "WDPG s1 ok waited=")
    [ "${dpg_line}" -gt 0 ] && [ "${s1_line}" -gt "${dpg_line}" ] \
        || fail "顺序破缺：DPG ok 行号 ${dpg_line:-无} 须小于 WDPG s1 ok 行号 ${s1_line:-无}（日志 ${QLOG}）"
    stop_qemu
    echo "boot-probe wdprobe: PASS（预期终点：fatal, halt；DPG ok 在第 ${dpg_line} 行、WDPG s1 ok 在第 ${s1_line} 行）"
}

run_zerofreq() {
    PROBE=zerofreq
    echo "boot-probe zerofreq: 起靴（zerofreq 与 noktest 同靴——预期 boot 一开头 TIMER 错误行加 halt）"
    # 注入者是 kernel/src/main.rs 的取频 boot 块，先于 ktest；noktest 只为不把 ktest
    # 的时序断言带进这一靴。帽 300 秒只兜结构性挂死（本地 TCG 一两秒到终态行；
    # 零频守卫缺失时解蔽后是定时器风暴，帽内到不了终态行——同样是红）。
    if ! wait_boot zerofreq 300 "TIMER: .*fatal, halt|KERNEL PANIC" \
        "-fw_cfg name=opt/berry/noktest,string=1 -fw_cfg name=opt/berry/zerofreq,string=on"; then
        echo "boot-probe zerofreq: FAIL: 300 秒内未见终态行（日志 ${QLOG}）"
        tail -n 20 "${QLOG}"
        stop_qemu
        exit 1
    fi
    no_panic
    need "zerofreq gate on" 1 "注入门自证行"
    # ctl=11（先 IMASK 后 ENABLE：两位都是 1）：定时器保持屏蔽的在行证据。boot 块在
    # 注入前把定时器置成已使能未屏蔽（ctl=01），故这里的 11 只可能来自致命臂自己
    # 的屏蔽——不写成 [01][01]：那会放过未屏蔽的 00/01/10。
    need "TIMER: CNTFRQ=0 dtb=none ctl=11 -> fatal, halt" 1 "零频致命停机行（ctl 须为 11）"
    # 取频块先于调度器、ktest 与用户态：以下各行整靴零次（`BENCH ok n=` 是调度器
    # 纪元的收尾行，`SMP: cpu_on` 是副核拉起行，`F FAST ok` 是首个任务态自测行）。
    local pat g_line f_line
    for pat in 'BENCH ok n=' 'SMP: cpu_on' 'F FAST ok' 'ROOTFS vmo=' 'KERNEL PANIC'; do
        need "${pat}" 0 "取频之后的标记（零频靴不得进调度）"
    done
    # 顺序钉：自证行在前、错误行在后。
    g_line=$(line_of "zerofreq gate on")
    f_line=$(line_of "TIMER: CNTFRQ=0 dtb=none ctl=11 -> fatal, halt")
    [ "${g_line}" -gt 0 ] && [ "${f_line}" -gt "${g_line}" ] \
        || fail "顺序破缺：zerofreq gate on 行号 ${g_line:-无} 须小于 TIMER 错误行行号 ${f_line:-无}（日志 ${QLOG}）"
    # 错误行之后串口静默至少 10 秒：隔 10 秒比两次日志字节数相等（halt 是 wfi
    # 循环，不是定时器风暴）。QEMU 进程须仍活——停的是客机，不是模拟器。
    local s1 s2
    s1=$(wc -c < "${QLOG}" | tr -d ' ')
    sleep 10
    s2=$(wc -c < "${QLOG}" | tr -d ' ')
    [ "${s1}" = "${s2}" ] || fail "错误行之后串口未静默：10 秒前 ${s1} 字节、10 秒后 ${s2} 字节（日志 ${QLOG}）"
    if ! kill -0 "${QPID}" 2>/dev/null; then
        fail "QEMU 进程已不在——零频靴须以 halt（wfi 循环）收场而非模拟器退出（日志 ${QLOG}）"
    fi
    stop_qemu
    echo "boot-probe zerofreq: PASS（预期终点：boot 一开头 TIMER 错误行加 halt，错误行在第 ${f_line} 行；日志 ${QLOG}）"
}

run_dtbfreq() {
    PROBE=dtbfreq
    local freq="${DTBFREQ_HZ:-62400000}"
    if ! [ "${freq}" -ge 1000000 ] 2>/dev/null; then
        echo "boot-probe dtbfreq: FAIL: DTBFREQ_HZ=${freq} 不是合理域内的整数频率（下限 1000000）" >&2
        exit 2
    fi
    local src="${LOGDIR}/boot-probe-dtbfreq-src.dtb" dtb="${LOGDIR}/boot-probe-dtbfreq-${freq}.dtb"
    echo "boot-probe dtbfreq: 起靴（设备树 /timer 补 clock-frequency=${freq} + zerofreq + noktest——预期整靴照常走完）"
    # QEMU virt 的设备树原文落盘（dumpdtb 写完即退），补一个 u32 属性后作 fw_cfg 文件递送。
    if ! ${QEMU} -machine virt,dumpdtb="${src}" -cpu cortex-a72 -m 128M -display none > /dev/null 2>&1 \
        || [ ! -s "${src}" ]; then
        echo "boot-probe dtbfreq: FAIL: QEMU dumpdtb 没有产出设备树（${src}）" >&2
        exit 1
    fi
    if ! python3 "$(dirname "${BASH_SOURCE[0]}")/dtb_set_prop.py" "${src}" "${dtb}" timer clock-frequency "${freq}"; then
        echo "boot-probe dtbfreq: FAIL: 给 /timer 补 clock-frequency 失败（${src} → ${dtb}）" >&2
        exit 1
    fi
    # 帽 300 秒只兜结构性挂死（noktest 靴与 entrychk 同量级）。补值没接上时寄存器
    # 读零且无补值，走 zerofreq 的致命臂——终态行是 TIMER 错误行，按 FAIL 报出。
    if ! wait_boot dtbfreq 300 "INTENT ok|KERNEL PANIC|fatal, halt" \
        "-fw_cfg name=opt/berry/dtb,file=${dtb} -fw_cfg name=opt/berry/noktest,string=1 -fw_cfg name=opt/berry/zerofreq,string=on"; then
        echo "boot-probe dtbfreq: FAIL: 300 秒内未见终态行（日志 ${QLOG}）"
        tail -n 20 "${QLOG}"
        stop_qemu
        exit 1
    fi
    no_panic
    need "fatal, halt" 0 "EL1 致命停机行（补值靴须走完）"
    need "zerofreq gate on" 1 "注入门自证行"
    need "TIMER: freq=${freq} src=dtb" 1 "补值生效自证行"
    # 在用频率对拍：boot 自测行 `F FAST ok` 的下一行是 rt_ticks（每轮均值）与
    # ref_cyc = rt_ticks × 1e9 / timer::cntfrq()（取频解析值）。按补值重算须逐位
    # 相等——补值写错、解析值没落到 cntfrq、或仍读寄存器，这一行都会红。
    local fl rt ref want
    fl=$(grep -A1 -E '^F FAST ok' "${QLOG}" | grep -E '^  rt_ticks=[0-9]+ ref_cyc=[0-9]+ ' | head -1)
    rt=$(printf '%s\n' "${fl}" | sed -nE 's/^  rt_ticks=([0-9]+) ref_cyc=([0-9]+) .*/\1/p')
    ref=$(printf '%s\n' "${fl}" | sed -nE 's/^  rt_ticks=([0-9]+) ref_cyc=([0-9]+) .*/\2/p')
    if [ -z "${rt}" ] || [ -z "${ref}" ]; then
        fail "没读到 F FAST ok 的 rt_ticks/ref_cyc 行（日志 ${QLOG}）"
    fi
    [ "${rt}" -gt 0 ] || fail "rt_ticks 为零，在用频率无从对拍（日志 ${QLOG}）"
    want=$((rt * 1000000000 / freq))
    [ "${ref}" = "${want}" ] \
        || fail "在用频率不是补值：rt_ticks=${rt} ref_cyc=${ref}，按 ${freq} Hz 应为 ${want}（日志 ${QLOG}）"
    stop_qemu
    echo "boot-probe dtbfreq: PASS（补值 ${freq} Hz 在用：rt_ticks=${rt} ref_cyc=${ref}；日志 ${QLOG}）"
}

case "${1:-}" in
    entrychk) run_entrychk ;;
    wdprobe) run_wdprobe ;;
    zerofreq) run_zerofreq ;;
    dtbfreq) run_dtbfreq ;;
    aitk) run_aitk ;;
    all) run_entrychk && run_wdprobe && run_zerofreq && run_dtbfreq && run_aitk ;;
    *)
        echo "用法: tools/boot-probes.sh entrychk|wdprobe|zerofreq|dtbfreq|aitk|all [内核 ELF]" >&2
        exit 2
        ;;
esac
