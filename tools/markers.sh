# 主 smoke（smoke.sh）与 SMP 冒烟（smoke-smp.sh）共用标记单源。
# 由来：smoke-smp.sh 原将双数组**复制**自 smoke.sh 并以 awk 计数对拍防漂
# 移（§5.1 最低限度方案）；S-5 收官后测试基建收尾刀抽出本文件单源化，
# 对拍守卫随退役（两脚本 source 本文件，漂移面构造性消失）。
# 元素约束沿袭：元素 = 引号串，**元素内不得含 `)`/引号**（历史 awk 计数
# 器的解析约束；今虽无计数器，加标记仍守此约束防回归）。
# 消费方：smoke.sh 裸相 32 + rootfs 相 56 + 自验臂 1；smoke-smp.sh 各相同双数组
# + 自验臂 1；smoke-image.sh（工程纪律刀阶段 2 收编）source 本文件——KERNEL_MARKERS =
# MARKERS 别名 + ECO_MARKERS 直用 + 全链相并入自验臂 1（原两处硬拷贝漂移面
# 消亡）；bcts-run.sh
# 活树自检态经本文件合成清单并做计数守卫（第四消费方——加标记须连
# TIER1_FLOOR_LIVE 与冻结件滚新，justfile test-host 义务行在册）。
# banner 形态正则唯一源 = 本文件 BANNER_FORM_RE（smoke.sh / smoke-smp.sh /
# smoke-image.sh 各恰一次消费——哨兵↔消费者 1:1 映射由直跑自检腿机查）。
# 自检腿：bash tools/markers.sh 直跑（source 时无副作用——只落数组、非空守卫
# 与三个见行即红助手的定义，paths.sh 先例）——canon 五表两两互非子串机查
# （白名单叠对须带理由）+ 1:1 映射机查 + 见行即红助手的牙与消费映射机查。

# 裸相 32 标记（boot 全链；G4-1 起 +DPG ok——demand 闭环自证；刀1 起
# +WAKESRC——per-source 唤醒记账 G1.5 单行，尾随 G1.5 ok；sim-S2 A2 起
# +FRZCYC——ktest freeze/thaw 两轮循环（SUS-NEG 之后、BL-OVF 之前）；
# sim-S3 起 +PSCI susp=0——boot 期 PSCI 深睡探测（EFI/EL2 门与 TCG
# FEATURES 拒三路同打）+PWRDEG——ktest 深睡降级证据链（ktest done 前）。
# 04 号审计基线缺口刀起 n=6→n=8（pick_scan/switch_pair 两项收口）；
# W3-Q98（02 号 IPC 审计落选三）n=8→n=9——send_recv_pair 入；W3-Q102
# （03 号分派审计测量面建议）n=9→n=10——svc_roundtrip 入（trailer 恒发
# 形态不变，计数面 9→10）。
MARKERS=("BerryOS boot" "KVA ok" "GIC ok" "FRAME ok" "HEAP ok" "SYSCALL ok" "TASK ok" "FP ok" "ASPACE ok" "VMO ok" "HANDLE ok" "POLICY ok" "ktest done" "BENCHXH ok" "BENCH ok n=10" "BENCHWAKE n=" "G1.5 ok" "WAKESRC acct=" "BLOCK ok" "WAIT ok" "CHAIN ok" "MANY ok" "PI ok" "INTENT ok" "FAST ok" "SVC ok" "AIDEMO ok" "DEMO ok" "DPG ok" "FRZCYC ok r=2" "PSCI susp=0" "PWRDEG ok d=1")

# rootfs 相 56 标记（G4-3 B 刀 +DPGN ok n=4——0x21 四早退负序（门/对齐/
# commit/身份验各断精确 errno）；C-lite +DPGS ok n=4——缺页风暴 N=4；G4-2
# +DPGP ok 跨进程供给面；THR 尾插随合并序；sim-S2 A2 +FRZ 两轮冻结循环
#——EL0 载体：thrchild 冻结轮数以退出码带出，svcmgr 收码打标（防子进程
# 标记字面量被冻结路径吞掉）；EL1 ktest 载体 = 裸相 FRZCYC，双载体执法）。
# 刀 A 计数锁数（TERMINAL 刀滚新）：APP ok n=10 / APPUI ok n=9 锁实数
#（槽集单源 = 10 槽：九枚 [ui]（APPDEMO/SETTINGS/FILES/PHOTOS/CAMERA/
# CONTACTS/MMS/BROWSER/TERMINAL——裁决 B deferred 记账入 ok）+ APPQUIET
# 批拉起形；APPUI = [ui] 九枚资产面）。
# 加/减应用槽随动契约同批改齐：本行两计数 + smoke-image.sh ECO_MARKERS
# 同对 + gui8-smoke.py MARK_APP_N10 + smoke.sh/smoke-smp.sh deferred 名单 +
# justfile spec 清单；破 100 再扩 APP_SLOTS 与 svcmgr 两位数字断言。
ROOTFS_MARKERS=("ROOTFS ok src=" "ROOTFS vmo=" "rootfs hello" "ECO ok" "STD ok" "STD err ok" "FILE ok" \
  "HEXYL ok" "BSH ok" "EXIT ok" "PIPE ok" "FS ok n=" "VIRTIO ok" "VBLK ok" "BLKD ok n=" "FAT ok n=" "FATW ok n=" "NET ok ping=" "DNS ok addr=" "TCP ok echo=" "LSN ok n=7" "TCPS ok echo=" "APP ok n=10" "APPUI ok n=9" "DIR ok n=" "CD ok" "U1 ok" "U2 ok" "U3 ok" "B1 ok n=4" "DF ok" "U4 ok" "TAB ok" "INT ok" "POLL ok" "EVS ok n=2" "SKT ok n=3" "EPL ok n=8" "NETS ok n=2" "MMP ok n=9" "CLK ok n=6" "SIG ok n=6" "PS ok n=" "BC ok" "M3DEMO ok n=5" "THR ok" "FRZ ok n=2" "DPGP ok" "INPUT ok" "DPGS ok n=4" "DPGN ok n=4" "FROZEN ok n=1" "WAKE ok n=1" "TOMB ok n=1" "CLI ok n=" "TERM ok n=")
# app-1 段 a-1 +FROZEN ok n=1（51→52）：freeze-first 自验——tomb_selftest 通道
# 判据（UP → suspend → 8s 零收 → thaw → RESUMED 全过才打）。与 T-1 的
# 「FRZ ok n=2」互非子串（F-R-O-Z-E-N 插元音），canon 机查已复核（对抗审查 L2）。
# app-1 段 b-1 +TOMB ok n=1（52→53，草案 v1.2 §6）：墓碑协议 v0 自验——
# PAUSESV1 → SAVED → reap0 → 记表 → relaunch → restored c=N+1 → reap1 →
# 表空全过才打（与 FROZEN ok 独立判）。canon：对全表 grep -F 互查过（含
# APP 族/FRZCYC）；备胎 TOMBST ok n=1 同过；APPTOMB ok n=1 含本串不可用。
# AM-1.5 +WAKE ok n=1（53→54，wake-pending 消费闭环）：tomb_selftest 冻结
# 窗 send PROBE → token 持有者 wait_one(SIGNAL_WAKE_PENDING) 收通知 →
# close(token) 解冻（Q1「唤醒即解冻」默认策略）→ PROBED 回环全过才打
#（与 FROZEN/TOMB 独立判互不连坐——发射序居两者之间）。canon：对全表
# grep -F 互查过（WAKESRC acct=/BENCHWAKE n= 均不含本串——'WAKE ok'
# 词中空格独有；本串亦非任何现役标记子串）。
# 命令行体验刀 +CLI ok n=/+TERM ok n=（54→56，均前缀式——步数单源在 bsh）：CLI = bsh cli_selftest
# 二十六步（体验刀六步：clear 7B 对拍/uname 前缀/uptime 数值域/sleep 1s 时钟差分/type
# 三分支/history 环回读；完善刀四步：>> 三态/|| 链/unset/管道切词带参；export 面刀 ⑩ 第 21 内建；作业控制 ⑪；遥测 free ⑫；引号 ⑬；ps ⑮；source 与分号注释 ⑯；全栈遗漏清偿刀 ⑰ 至 ㉖ 十步——路径面/派发一致性/解析拒形/赋值前缀/注入对抗/纯函数面/作业与 source 生命周期/收杀与写侧放弃面/编辑器纯面/子 bsh 端到端）；TERM = bsh term_selftest
# 三步（spawn 子 bsh stdin_feed 喂两命令+尾字节 \x03 驱动私有 stdout 收齐
# 提示符/回显/两结果行/^C 回显与 prompt 重显 → terminate 130 收口）。CLI 前缀式（n= 单源在 bsh——步数变动免改本表，FS ok n= 同款）。
# canon：对全表 grep -F 互查过——"CLI ok"与"CLK ok"位 3 I≠K 互非子串
#（正反两向）；"TERM ok"词头 T-E-R-M 现役唯一（FROZEN/FRZCYC 不含）；
# 两新串亦非任何现役标记子串、现役标记亦非其子串。

# sim-S1/sim-S2 RX 专属标记（smoke.sh RX 相 serial1 注入后才出现；rootfs 相
# 无注入 client，不并入 ROOTFS_MARKERS——否则 rootfs 相标记门恒假红）。
# 消费点 = smoke.sh RX 相 sim 段（对拍 sweep，防死单源）；PWRKEY = sim-S2
# A4② PM 微相（QMP system_powerdown 注入 PL061 无主 IRQ）。
RX_MARKERS=("SIMBAT ok seq=" "BATT ok pct=" "PWRKEY unowned n=")

# 自验臂成功行（rootfs 相；2026-11-24 九刀收口）：只判「在场」的小表。svcmgr
# 喂料自验臂（对端先死即停的端到端面，同时是忙核派发尾回收驱动点的门禁）
# 成功打 `FEEDDEAD ok`，失败打 `FEEDDEAD FAIL <因>`——成功行经本表断言在场，
# 失败行由下方 feeddead_fail_check 见行即红。只判失败行留着缺口：自验臂整条
# 被跳过时冒烟照绿——本表补成功行在场断言。不入 ROOTFS_MARKERS：那张表是
# BCTS 冻结面（加成员须连冻结件与 TIER1_FLOOR_LIVE 滚新，属发版动作），本表
# 随刀增删（长度由 tools/facts.py 的 smoke_arm 键计数）。消费点 = smoke.sh 带
# rootfs 的各靴（rootfs 相逐项断言；RX 与 FAT 子目录、FAT 持久化三相经
# ALL_MARKERS 同轮询）+ smoke-smp.sh rootfs 相（poll_markers）+ smoke-image.sh
# 全链相（SMOKE_PHASES=boot 档不等生态行，不并入）。
ARM_MARKERS=("FEEDDEAD ok")

# EFI 路生态 52（工程纪律刀阶段 2 自 smoke-image.sh 逐字迁入——收编第三
# 消费方硬拷贝漂移面；历史沿革长注留在 smoke-image.sh 原地不随迁）。
# 断言语义 = smoke-image.sh grep -cF 存在性 ≥1（健康 boot 各恰一次是日志
# 观察面非断言面）；WM ok 与 LAUNCH 双为 EFI 专属（GUI-5/GUI-8 起）；无
# virtio 面——VIRTIO/FAT/NET/DIR/CD 族不在断言面。加标记义务行同 rootfs
# 面：连 smoke-image.sh 断言注释与 justfile spec 清单同批改齐。
ECO_MARKERS=("rootfs hello" "ECO ok" "STD ok" "STD err ok" "FILE ok" "HEXYL ok" "BSH ok" "EXIT ok" "APP ok n=10" "APPUI ok n=9" "PIPE ok n=" "FS ok n=" "U1 ok" "U2 ok" "U3 ok" "B1 ok n=4" "U4 ok" "TAB ok" "INT ok" "POLL ok" "PS ok n=" "BC ok" "THR ok" "DPGP ok" "DPGS ok n=4" "DPGN ok n=4" "FROZEN ok n=1" "WAKE ok n=1" "TOMB ok n=1" "MMP ok n=9" "CLK ok n=6" "SIG ok n=6" "CLI ok n=" "TERM ok n=" "FBW ok" "FBSERVE ok" "GFX ok" "GFXF ok n=" "WM ok" "LAUNCH ok" "PAGE ok n=" "CBOX ok n=" "gfx: k4a hz=" "gfx: k4t p99=" "gfx: k4s n=" "launcher: telem f=" "gfx: k6p n=4" "gfx: k6h hz=" "P5C ok latch=" "BANDC ok" "BANDR ok n=" "WMSUB ok")

# banner 形态正则唯一源（工程纪律刀阶段 2 收编三处逐字拷贝：smoke.sh /
# smoke-smp.sh / smoke-image.sh 的 grep -Eq 形态边）。语义 = 版本管理标准
# §3 G-ver-2：`BerryOS boot <semver> (<ident>[ rustc<ver> dbg|rel])`。
# 消费契约：每脚本恰一次 `grep -Eq "$BANNER_FORM_RE"`（1:1 映射自检机查
# ——再复制正则字面量即红；消费者 = smoke.sh / smoke-smp.sh / smoke-image.sh /
# bcts-run.sh 镜像腿——Rust 主判定 tools/bctsrun/src/efiboot.rs 与 parity
# oracle 同形）；子串断言（MARKERS[0] "BerryOS boot"）归各
# 消费脚本原样保留，本变量只管形态边。nogit 拒收与 ident 源
# （kernel/build.rs git_ident()）不在此面。
# 只扩大系统版本的形态；标签一致性与真实发版仍由版本门负责。
BANNER_FORM_RE='BerryOS boot [0-9]+\.[0-9]+\.[0-9]+(-beta\.[1-9][0-9]*)? \([A-Za-z0-9.-]+( rustc[A-Za-z0-9.?]+ (dbg|rel))?\)'

# 防假绿兜底：单源被误清空 = 轮询零等待恒过——非空断言 loud 拒（P6 A-5
# 「基准重产义务要有机器守卫」族精神沿袭）。
[ "${#MARKERS[@]}" -gt 0 ] && [ "${#ROOTFS_MARKERS[@]}" -gt 0 ] && [ "${#RX_MARKERS[@]}" -gt 0 ] && [ "${#ECO_MARKERS[@]}" -gt 0 ] \
  && [ "${#ARM_MARKERS[@]}" -gt 0 ] || {
  echo "markers.sh: 标记数组为空（单源被误清？）——拒跑防假绿" >&2
  exit 1
}

# —— 见行即红助手（smoke.sh / smoke-smp.sh / smoke-image.sh 共用单源；三脚本
# 的失败函数前缀各异，故这里只组消息、经实参指定的失败函数转交）。调用位 =
# 标记轮询体、换档（上一只 QEMU 已停、日志已落定）与收尾全量扫（末者只有
# smoke.sh 有）——任一处缺席即对应窗口变哑；自检机查「三脚本不得本地定
# 义、各至少一调、停机行助手与降级行助手逐处相邻且实参相同」，各窗口里是否都接了靠评审。形参：$1 相名（报错点名用）；$2
# 日志路径（缺省 ${LOG}——当前靴的串口日志）；$3 失败函数名（缺省 fail——
# 被核日志不是当前靴的 ${LOG} 时须转给会 tail 对应日志的失败函数，如
# smoke-image.sh 的 fail7、smoke.sh 收尾全量扫的 fail_scan）。三枚命中都经失败
# 函数转交；未命中时 `kernel_panic_check` 返回零，另三枚返回 grep 的非零——调用点
# 一律不接返回值。
#
# 退出回收两条延迟队列的溢出响亮行（kernel/src/process.rs HT_DRAINQ 块头注、
# sched 的 REAPQ 压队口）：`reapq overflow (leak)` = Task 与 16KiB 内核栈按溢出
# 处置泄漏；`ht_drainq overflow (sync fallback)` = 退出钩子内同步排水（延迟
# 尖峰）。健康靴零出现——见行即红，不等标记超时。子串匹配（行可能与洪流粘
# 在同一物理行）。
reclaim_overflow_check() {
  local label="$1" log="${2:-$LOG}" failfn="${3:-fail}"
  LC_ALL=C grep -aqE '(reapq|ht_drainq) overflow' "$log" \
    && "$failfn" "退出回收队列溢出（${label}——排水点到不了或队列容量不足）：$(LC_ALL=C grep -aoE '(reapq|ht_drainq) overflow \([a-z ]+\)' "$log" | LC_ALL=C sort -u | LC_ALL=C tr '\n' ';')"
}
# svcmgr 喂料自验臂的响亮失败行 `FEEDDEAD FAIL <因>`（通道 DEAD 错误面的
# 端到端自验——user/bins/svcmgr 的 feeddead_fail）：成功行与失败行互斥出现，
# 只等成功行要等满标记帽、且失败尾摘录早已不含该行——见行即红。子串匹配同上。
feeddead_fail_check() {
  local label="$1" log="${2:-$LOG}" failfn="${3:-fail}"
  LC_ALL=C grep -aqF 'FEEDDEAD FAIL' "$log" \
    && "$failfn" "svcmgr 通道 DEAD 自验失败（${label}）：$(LC_ALL=C grep -ao 'FEEDDEAD FAIL [a-z ]*' "$log" | head -1)"
}
# 按需调页自供族的降级行（2026-12-01，多核存量红清偿刀）：svcmgr 的 dpgp、storm、
# negative、bench、foot、dpgf、dpgx、x5 一族在任一步放弃时打 `eco: dpg…`、`eco: x5…`
# 降级行（成功标记与降级行互斥出现）。最常见的一种放弃是供给步把内核的让位当成了
# 致命错——0x21 在请求池里有别人的武装请求、还没有属于本窗的时立刻回 -EINVAL 而不
# 睡——子进程三十秒后被 pager 看门狗杀。这一族只在带 rootfs 的相是标记断言面，裸相
# 与专项相里它静默失败了很久（同一趟多核冒烟的裸相里，带调度修法的内核 39 靴 37 次
# 放弃）——见行即红，哪个相都不许它静默。前缀 dpg 与 x5 在 svcmgr 里只归这一族
# （user/bins/svcmgr/src/main.rs 的 eco_note 调用）；预缺页自检每一靴恰打一次的
# `prefault: pager watchdog fired` 是它的验看门狗行，不在判读串里。族里另有三条容差
# 观测行 `eco: dpgf t-37`、`eco: dpgx t-37`、`eco: x5 t-37`（svcmgr 的 `park_terminate`：
# 停泊子先于 terminate 退出，-37 是合法收割态，打了标记照走成功路径）——不是降级，
# 不计，与 `tools/smoke-dpgsoak.sh` 同口径；三条都在门控臂里（dpgf.on、dpgx.on、
# x5.on），三个消费脚本眼下不递这些卷内件。子串匹配同上。
dpg_degrade_check() {
  local label="$1" log="${2:-$LOG}" failfn="${3:-fail}" hits
  hits=$(LC_ALL=C grep -aoE 'eco: (dpg|x5)[a-z0-9]* [a-z0-9-]+' "$log" | LC_ALL=C grep -avF ' t-37' | LC_ALL=C sort -u | LC_ALL=C tr '\n' ';')
  [ -n "$hits" ] \
    && "$failfn" "按需调页自供族降级（${label}——供给步或收尾步放弃：查内核让位被当成致命错、pager 看门狗击杀、源页未提交）：$hits"
}
# 内核停机行（致命行零次，反向标记）：`KERNEL PANIC`（kernel 的 panic 处理器自报，
# 其后两行是位置与消息）与 `-> fatal, halt`（arch 的异常停机行）。两种停机在多核
# 上都只停当核：他核与他任务续跑、标记照常到齐；开机自测里任务语境的断言（如
# ai_demo 的噪声底）触发后，任务被杀、靴照走、`ktest done` 照打——信号只有该
# 测试的 ok 行缺席，静默测试则连这点都没有。只数标记的门对它们零鉴别力：见行
# 即红，把致命行连同其后两行带进失败行。日志缺席或读失败同样判红（无从判起
# 不得当零次）。三个冒烟脚本里没有以这两种停机为预期终点的相；以致命停机收
# 场的探针靴（tools/boot-probes.sh 的 wdprobe 与 zerofreq）自带断言、不经本助手。固有局
# 限：停机行头不在 PRINT_LOCK 内，多核下可能被对核的打印从中间撕开，整串匹配
# 即漏。-a 必在（串口日志含转义序列与 NUL）。子串匹配同上。
# 读失败按 grep 的**退码**判（2026-12-03 补）：退 ≥2 即数不出来，不看 stdout——GNU
# grep 对目录操作数照吐一行 0 再退 2，只看 stdout 会当零次放行（BSD grep 不吐，
# 原先只是碰巧判红）；tools/bctsrun 的 Rust 镜像在 Linux 的 CI 上与真助手逐句对拍，
# 两种 grep 须同归。退 0/1 = 数出来了（有/无命中）。
# 判读管道一律 `LC_ALL=C`（2026-12-03 停机行助手起，2026-12-05 补齐其余三枚助手与
# 各门脚本）：macOS 的 BSD grep 在 UTF-8 语区（终端缺省）对「非法字节排在该行命中串
# 之前」的行不认（`-E`、`-F` 都一样，计数得 0），BSD `tr` 遇到非法字节直接报 Illegal
# byte sequence 截断——串口日志夹坏字节时致命/降级/标记行漏判、摘录断在坏字节处。
# C 语区按字节判；GNU grep（CI）与 bctsrun 的 Rust 镜像本就按字节判，两边在哪种语区
# 下都同归。四枚助手作为被 source 的库函数逐条命令钉 `LC_ALL=C`（不污染调用方环境），
# 各独立门脚本则在文件头 `export LC_ALL=C` 覆盖全部 grep/tr/sort 并由下方自检机查。
kernel_panic_check() {
  local label="$1" log="${2:-$LOG}" failfn="${3:-fail}" got
  got=$(LC_ALL=C grep -acE 'KERNEL PANIC|-> fatal, halt' "$log" 2>/dev/null)
  [ "$?" -le 1 ] || got=""
  case "$got" in
    ''|*[!0-9]*) "$failfn" "内核停机行无从判起（${label}——串口日志缺席或读失败：${log:-未传}）"; return 1 ;;
  esac
  [ "$got" -eq 0 ] && return 0
  "$failfn" "内核停机（${label}，致命行 ${got} 处）：$(LC_ALL=C grep -a -A2 -E 'KERNEL PANIC|-> fatal, halt' "$log" | LC_ALL=C tr -d '\000' | head -3 | LC_ALL=C tr '\n' ';')"
  return 1
}

# —— main-guard 自检腿（直跑本文件即自检，等价 --selftest（实参忽略——
# justfile 接线行形态统一）；source 时不做任何事——paths.sh 先例）。工程
# 纪律刀阶段 2 立面（规则/16 §2）：canon 五表两两互非子串机查（白名单叠
# 对须带理由——新增叠对先补白名单再入表）+ 哨兵↔消费者 1:1 映射机查 + 活树
# 清单镜像语面守卫 + 见行即红助手的牙与消费映射机查。检测器变哑即红。
if [[ "${BASH_SOURCE[0]}" == "$0" ]]; then
  SELF_DIR=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
  fail_self() { echo "markers.sh 自检 FAIL: $1" >&2; exit 1; }
  # canon 白名单：既有叠对（新入表标记与现役互非子串是门槛，叠对必须在此占号并写理由）。
  canon_allowed() {
    case "$1|$2" in
      "DEMO ok|AIDEMO ok") return 0 ;;      # 同链族：AIDEMO 自测与 demo 打印同链共存，弱化面历史在案接受
      "DEMO ok|M3DEMO ok n=5") return 0 ;;  # 同上族跨表（rootfs 相）
      "PIPE ok|PIPE ok n=") return 0 ;;     # 跨脚本异日志：rootfs 相（smoke.sh）与 EFI 路（smoke-image.sh）不同 LOG，无同日志混叠面
    esac
    return 1
  }
  all_markers=()
  for v in "${MARKERS[@]}"; do all_markers+=("M|$v"); done
  for v in "${ROOTFS_MARKERS[@]}"; do all_markers+=("R|$v"); done
  for v in "${RX_MARKERS[@]}"; do all_markers+=("X|$v"); done
  for v in "${ECO_MARKERS[@]}"; do all_markers+=("E|$v"); done
  for v in "${ARM_MARKERS[@]}"; do all_markers+=("A|$v"); done
  for a in "${all_markers[@]}"; do
    for b in "${all_markers[@]}"; do
      va=${a#*|}; vb=${b#*|}
      [ "$va" = "$vb" ] && continue
      case "$vb" in
        *"$va"*) canon_allowed "$va" "$vb" || fail_self "canon 子串叠：'$va' ⊂ '$vb'——互非子串是入表门槛，确需叠对先补白名单并写理由" ;;
      esac
    done
  done
  printf '%s\n' 'BerryOS boot 0.2.0 (abc123)' | LC_ALL=C grep -Eq "$BANNER_FORM_RE" \
    || fail_self '稳定版 banner 未通过'
  printf '%s\n' 'BerryOS boot 0.2.1-beta.2 (v0.2.1-beta.2-3-gabc123 rustc1.97.0 dbg)' \
    | LC_ALL=C grep -Eq "$BANNER_FORM_RE" || fail_self 'Beta banner 未通过'
  for version in 0.2.1-beta. 0.2.1-beta.0 0.2.1-beta.01 0.2.1-beta.2.extra; do
    if printf 'BerryOS boot %s (abc123)\n' "$version" | LC_ALL=C grep -Eq "$BANNER_FORM_RE"; then
      fail_self "非法 Beta banner 通过：$version"
    fi
  done
  for f in smoke.sh smoke-smp.sh smoke-image.sh bcts-run.sh; do
    p="$SELF_DIR/$f"
    [ -f "$p" ] || fail_self "消费脚本缺席：$f"
    n=$(grep -c '\$BANNER_FORM_RE' "$p" || true)
    [ "$n" -eq 1 ] || fail_self "$f 引用 \$BANNER_FORM_RE ${n} 次（哨兵↔消费者必须 1:1——复制正则字面量即红）"
  done
  dup=$(grep -l '^ECO_MARKERS=(' "$SELF_DIR"/*.sh 2>/dev/null | grep -v 'markers.sh$' || true)
  [ -z "$dup" ] || fail_self "ECO_MARKERS 定义出 markers.sh 之外：$(echo $dup)"
  hard=$(grep -l '^KERNEL_MARKERS=("[A-Za-z]' "$SELF_DIR"/*.sh 2>/dev/null || true)
  [ -z "$hard" ] || fail_self "KERNEL_MARKERS 硬拷贝残存：$(echo $hard)（应改 markers.sh MARKERS 别名——别名形态以 \$ 开头，字母开头即字面量硬拷贝）"
  # 活树清单镜像语面守卫（tools/bctsrun 的 live 镜像把「去首空白后以 `NAME=(`
  # 起头」的行读成数组——五个标记数组之外还读到自检块自己的临时表 all_markers，
  # 空数组、不进守卫与 TSV）：数组赋值行恰六处、按文件序——多出任何一处（新
  # 标记数组，或助手、自检块里的临时表）都须先进镜像与这份清单，否则镜像读到
  # 的数组面与真文件无人对读。
  defs=$(grep -oE '^[[:space:]]*[A-Za-z_][A-Za-z0-9_]*=\(' "$SELF_DIR/markers.sh" | tr -d ' ' | tr '\n' ' ')
  [ "$defs" = "MARKERS=( ROOTFS_MARKERS=( RX_MARKERS=( ARM_MARKERS=( ECO_MARKERS=( all_markers=( " ] \
    || fail_self "行首数组赋值面漂移：实得 [${defs}]（应恰为 MARKERS、ROOTFS_MARKERS、RX_MARKERS、ARM_MARKERS、ECO_MARKERS 五个标记数组加自检临时表 all_markers，六处按文件序）"
  # 见行即红助手的牙（合成日志直调，失败函数传自检桩）：干净日志零触发、失败
  # 行粘在别的串中段仍带相名触发——改坏判读串、丢相名或清空助手体都红在这里。
  _capf=$(mktemp "${TMPDIR:-/tmp}/berryos-markers-selftest.XXXXXX")
  _log=$(mktemp "${TMPDIR:-/tmp}/berryos-markers-selftest.XXXXXX")
  trap 'rm -f "$_capf" "$_log"' EXIT
  _die() { fail_self "见行即红助手对干净日志触发了（$1）"; }
  _rec() { printf '%s\n' "$1" > "$_capf"; }
  printf 'BerryOS boot 0.2.0 (x)\nktest done\nFEEDDEAD ok\n' > "$_log"
  reclaim_overflow_check 干净对照 "$_log" _die
  feeddead_fail_check 干净对照 "$_log" _die
  kernel_panic_check 干净对照 "$_log" _die
  printf 'ktest done\nDPGP ok\nDPGS ok n=4\nDPGN ok n=4\nxx prefault: pager watchdog fired nr=0x61 far=0xa0000 yy\nDPG ovfl\n' > "$_log"
  # 容差观测行（park_terminate 的 t-37）与形近而非法的行都不许触发：带十六进制尾巴的内核行
  # （`far=0x5` 加空格）、小写的 dpg: 打印、没有冒号的 eco、不粘在 eco: 后面的 x5c。
  printf 'yy eco: dpgf t-37\neco: dpgx t-37 zz\nfar=0x5 eco: x5 t-37\n[1][I] dpg: pager watchdog fired nr=0x61\necodpg sup\nx5c dpgs ok\n' >> "$_log"
  dpg_degrade_check 干净对照 "$_log" _die
  printf 'xx reapq overflow (leak) yy\nzz FEEDDEAD FAIL fed not dead yy\n' > "$_log"
  : > "$_capf"
  reclaim_overflow_check 自检相 "$_log" _rec
  grep -q '自检相' "$_capf" && grep -q 'reapq overflow (leak)' "$_capf" \
    || fail_self "reclaim_overflow_check 未对溢出行带相名触发：[$(cat "$_capf")]"
  : > "$_capf"
  feeddead_fail_check 自检相 "$_log" _rec
  grep -q '自检相' "$_capf" && grep -q 'FEEDDEAD FAIL fed not dead' "$_capf" \
    || fail_self "feeddead_fail_check 未对失败行带相名触发：[$(cat "$_capf")]"
  printf 'AAdpWWWW eco: dpgs sup\nDPGP ok\nzz eco: dpgn commit yy\nqq eco: x5 sup yy\nww eco: dpgf t-37\n' > "$_log"
  : > "$_capf"
  dpg_degrade_check 自检相 "$_log" _rec
  grep -q '自检相' "$_capf" && grep -q 'dpgs sup' "$_capf" && grep -q 'dpgn commit' "$_capf" && grep -q 'x5 sup' "$_capf" \
    || fail_self "dpg_degrade_check 未对降级行带相名触发（dpg 与 x5 两个前缀都要进失败行）：[$(cat "$_capf")]"
  ! grep -q 't-37' "$_capf" \
    || fail_self "dpg_degrade_check 把容差观测行 t-37 记成了降级：[$(cat "$_capf")]"
  # 只有容差观测行的日志：零触发。
  printf 'eco: dpgf t-37\nzz eco: x5 t-37 yy\n' > "$_log"
  dpg_degrade_check 容差对照 "$_log" _die
  # 停机行：自报头三行（位置与消息）都进失败行；行粘在洪流串中段仍触发。
  printf 'qqKERNEL PANIC rr\n  at kernel/src/ktest.rs:1:2\n  some assert message\nktest done\n' > "$_log"
  : > "$_capf"
  kernel_panic_check 自检相 "$_log" _rec
  grep -q '自检相' "$_capf" && grep -q 'KERNEL PANIC' "$_capf" && grep -q 'kernel/src/ktest.rs:1:2' "$_capf" \
    && grep -q 'some assert message' "$_capf" \
    || fail_self "kernel_panic_check 未对停机行带相名与自报三行触发：[$(cat "$_capf")]"
  # 异常停机行同样触发；带 NUL 的日志靠 -a 仍按文本判。
  printf '=== EXCEPTION: sync ===\n  -> fatal, halt\n' > "$_log"
  : > "$_capf"
  kernel_panic_check 自检相 "$_log" _rec
  grep -q '自检相' "$_capf" && grep -q 'fatal, halt' "$_capf" \
    || fail_self "kernel_panic_check 未对异常停机行触发：[$(cat "$_capf")]"
  printf 'a\000bKERNEL PANIC\n' > "$_log"
  : > "$_capf"
  kernel_panic_check 自检相 "$_log" _rec
  grep -q 'KERNEL PANIC' "$_capf" \
    || fail_self "kernel_panic_check 对带 NUL 的日志未按文本判到停机行：[$(cat "$_capf")]"
  # 命中串之前夹非法字节（同一行）：macOS 的 BSD grep 在 UTF-8 语区（终端缺省）对这种
  # 行不认——四枚助手的 grep/sort/tr 一律 C 语区。核对捕获文件的 grep 也须 C 语区，否则
  # 自检自己在 UTF-8 语区下跟着漏判。这一组腿的牙在 BSD grep（`/usr/bin/grep`）加 UTF-8
  # 语区下显形。
  printf 'xx\377\376KERNEL PANIC\n  at \377/x.rs:1:2\n  msg\303\n' > "$_log"
  : > "$_capf"
  kernel_panic_check 自检相 "$_log" _rec
  LC_ALL=C grep -q 'KERNEL PANIC' "$_capf" \
    || fail_self "kernel_panic_check 在 ${LC_ALL:-${LC_CTYPE:-C}} 语区漏判了命中串前夹非法字节的停机行：[$(LC_ALL=C cat "$_capf")]"
  LC_ALL=C grep -aqF "$(printf 'xx\377\376KERNEL PANIC;  at \377/x.rs:1:2;')" "$_capf" \
    || fail_self "kernel_panic_check 的摘录没原样带出命中行里的字节：[$(LC_ALL=C cat "$_capf")]"
  printf 'xx\377\376reapq overflow (leak) yy\nzz\377\376FEEDDEAD FAIL fed not dead\nAA\377\376eco: dpgs sup\n\377eco: x5 sup\n\377eco: dpgf t-37\n' > "$_log"
  : > "$_capf"
  reclaim_overflow_check 自检相 "$_log" _rec
  LC_ALL=C grep -q 'reapq overflow (leak)' "$_capf" \
    || fail_self "reclaim_overflow_check 在 ${LC_ALL:-${LC_CTYPE:-C}} 语区漏判了命中串前夹非法字节的溢出行：[$(LC_ALL=C cat "$_capf")]"
  : > "$_capf"
  feeddead_fail_check 自检相 "$_log" _rec
  LC_ALL=C grep -q 'FEEDDEAD FAIL fed not dead' "$_capf" \
    || fail_self "feeddead_fail_check 在 ${LC_ALL:-${LC_CTYPE:-C}} 语区漏判了命中串前夹非法字节的失败行：[$(LC_ALL=C cat "$_capf")]"
  : > "$_capf"
  dpg_degrade_check 自检相 "$_log" _rec
  LC_ALL=C grep -q 'dpgs sup' "$_capf" && LC_ALL=C grep -q 'x5 sup' "$_capf" && ! LC_ALL=C grep -q 't-37' "$_capf" \
    || fail_self "dpg_degrade_check 在 ${LC_ALL:-${LC_CTYPE:-C}} 语区漏判了命中串前夹非法字节的降级行或误记 t-37：[$(LC_ALL=C cat "$_capf")]"
  # 日志缺席与读失败：无从判起即红，不得当零次放行。
  rm -f "$_log"
  : > "$_capf"
  kernel_panic_check 自检相 "$_log" _rec
  grep -q '无从判起' "$_capf" \
    || fail_self "kernel_panic_check 对缺席日志未判红（当零次放行即门变哑）：[$(cat "$_capf")]"
  # 日志路径是目录：读失败同归。GNU grep 对目录照吐一行 0 再退 2——按退码判，不当
  # 零次（这一腿的牙只在 GNU grep 上看得见：BSD grep 读失败不吐计数）。
  mkdir "$_log.d"
  : > "$_capf"
  kernel_panic_check 自检相 "$_log.d" _rec
  grep -q '无从判起' "$_capf" \
    || fail_self "kernel_panic_check 对目录未判红（GNU grep 对目录吐 0 且退 2，须按退码判）：[$(cat "$_capf")]"
  rmdir "$_log.d"
  # 默认实参腿：生产里的调用位多数不传日志与失败函数，靠 `${2:-$LOG}` 与
  # `${3:-fail}`——默认值接坏（读错路径、调了空命令）即整段变哑，显式实参的
  # 腿盖不到。子壳里设 LOG、自定义 fail，经 source 进来的助手须走到这两个默认值。
  printf 'KERNEL PANIC\n  at kernel/src/x.rs:1:1\n' > "$_log"
  _dout=$(LOG="$_log" bash -c 'fail() { echo "DEFAULT-FAIL $1" >&2; exit 3; }
    source "$1" && kernel_panic_check 默认腿' _ "$SELF_DIR/markers.sh" 2>&1)
  _drc=$?
  [ "$_drc" -eq 3 ] && printf '%s' "$_dout" | grep -q 'DEFAULT-FAIL' && printf '%s' "$_dout" | grep -q '默认腿' \
      && printf '%s' "$_dout" | grep -q 'KERNEL PANIC' \
    || fail_self "kernel_panic_check 走不到默认日志或默认失败函数（rc=${_drc}：$(printf '%s' "$_dout" | head -c 200)）"
  printf 'ktest done\n' > "$_log"
  LOG="$_log" bash -c 'fail() { echo "DEFAULT-FAIL $1" >&2; exit 3; }
    source "$1" && kernel_panic_check 默认干净' _ "$SELF_DIR/markers.sh" 2>&1 \
    || fail_self "kernel_panic_check 默认实参对干净日志触发了"
  # 降级行助手同一组默认实参腿（它未命中时返回非零，干净腿不接返回值、只看有没有触发）。
  printf 'ktest done\nxx eco: dpgs sup yy\n' > "$_log"
  _dout=$(LOG="$_log" bash -c 'fail() { echo "DEFAULT-FAIL $1" >&2; exit 3; }
    source "$1" && dpg_degrade_check 默认腿' _ "$SELF_DIR/markers.sh" 2>&1)
  _drc=$?
  [ "$_drc" -eq 3 ] && printf '%s' "$_dout" | grep -q 'DEFAULT-FAIL' && printf '%s' "$_dout" | grep -q 'dpgs sup' \
    || fail_self "dpg_degrade_check 走不到默认日志或默认失败函数（rc=${_drc}：$(printf '%s' "$_dout" | head -c 200)）"
  printf 'ktest done\nxx eco: dpgf t-37 yy\n' > "$_log"
  _dout=$(LOG="$_log" bash -c 'fail() { echo "DEFAULT-FAIL $1" >&2; exit 3; }
    source "$1"; dpg_degrade_check 默认干净; true' _ "$SELF_DIR/markers.sh" 2>&1)
  ! printf '%s' "$_dout" | grep -q 'DEFAULT-FAIL' \
    || fail_self "dpg_degrade_check 默认实参对只含容差观测行的日志触发了"
  rm -f "$_capf" "$_log"
  # 见行即红助手的消费映射：三个消费脚本各不得本地定义（遮蔽单源）、不得硬
  # 拷贝四枚判读串、各至少调一次——任一缺席即该脚本的对应窗口变哑。
  for f in smoke.sh smoke-smp.sh smoke-image.sh; do
    p="$SELF_DIR/$f"
    for h in reclaim_overflow_check feeddead_fail_check dpg_degrade_check kernel_panic_check; do
      n=$(grep -cE "^[[:space:]]*(function[[:space:]]+)?${h}[[:space:]]*[({]" "$p" || true)
      [ "$n" -eq 0 ] || fail_self "$f 本地定义了 ${h}（遮蔽 markers.sh 单源——改回调单源助手）"
      n=$(grep -cE "^[[:space:]]*${h}[[:space:]]" "$p" || true)
      [ "$n" -ge 1 ] || fail_self "$f 零调用 ${h}（见行即红面在该脚本变哑）"
    done
    n=$(grep -c '(reapq|ht_drainq) overflow' "$p" || true)
    [ "$n" -eq 0 ] || fail_self "$f 硬拷贝溢出行判读串 ${n} 处（判读单源 = markers.sh 的 reclaim_overflow_check）"
    n=$(grep -c 'grep.*FEEDDEAD FAIL' "$p" || true)
    [ "$n" -eq 0 ] || fail_self "$f 硬拷贝 FEEDDEAD FAIL 判读 ${n} 处（判读单源 = markers.sh 的 feeddead_fail_check）"
    n=$(grep -cE 'grep.*(KERNEL PANIC|fatal, halt)' "$p" || true)
    [ "$n" -eq 0 ] || fail_self "$f 硬拷贝停机行判读 ${n} 处（判读单源 = markers.sh 的 kernel_panic_check）"
    n=$(grep -cE 'grep.*eco: (dpg|x5)' "$p" || true)
    [ "$n" -eq 0 ] || fail_self "$f 硬拷贝按需调页降级行判读 ${n} 处（判读单源 = markers.sh 的 dpg_degrade_check）"
    n=$(grep -cE '^[[:space:]]*(source|\.)[[:space:]]+"\$SCRIPT_DIR/markers\.sh"' "$p" || true)
    [ "$n" -eq 1 ] || fail_self "$f source markers.sh ${n} 次（须恰一次——不 source 时四个助手都是 command not found，set -u 的轮询环把非零当普通失败吞掉，见行即红面全哑）"
    # 停机行助手的调用数下限（现行全量：主链 42、多核 32、镜像 9——每一靴的轮询
    # 体与换档核之外，标记到齐后的注入与金丝雀等待环、裸门控相的环内与环后、
    # 各相杀靴点〔上一只 QEMU 停妥之后、分相早退之前——标记到齐也不算过〕也都
    # 接了）——新靴、新等待环漏接即红；接线变了同步抬下限。
    case "$f" in smoke.sh) floor=42 ;; smoke-smp.sh) floor=32 ;; smoke-image.sh) floor=9 ;; esac
    n=$(grep -cE "^[[:space:]]*kernel_panic_check[[:space:]]" "$p" || true)
    [ "$n" -ge "$floor" ] || fail_self "$f 调 kernel_panic_check ${n} 次（下限 ${floor}）"
    # 按需调页降级行助手与停机行助手同窗口接线（2026-12-01 起 1:1），同一个下限。
    n=$(grep -cE "^[[:space:]]*dpg_degrade_check[[:space:]]" "$p" || true)
    [ "$n" -ge "$floor" ] || fail_self "$f 调 dpg_degrade_check ${n} 次（下限 ${floor}——与停机行助手同窗口）"
    # 逐处 1:1：每一处停机行助手的下一行就是降级行助手，实参相同（行尾注释不计）——
    # 删一处、在别处多加一处、实参传错，光数个数看不出来。
    _pair=$(awk '/^[[:space:]]*kernel_panic_check[[:space:]]/ { a = $0; sub(/^[[:space:]]*kernel_panic_check[[:space:]]+/, "", a); sub(/[[:space:]]+#.*$/, "", a); k = NR; next }
      k && NR == k + 1 { if ($0 !~ /^[[:space:]]*dpg_degrade_check[[:space:]]/) print NR ": 下一行不是降级行助手"; else { b = $0; sub(/^[[:space:]]*dpg_degrade_check[[:space:]]+/, "", b); sub(/[[:space:]]+#.*$/, "", b); if (b != a) print NR ": 实参不同" } }' "$p")
    [ -z "$_pair" ] || fail_self "$f 的停机行助手与降级行助手没有逐处相邻、实参相同：$(printf '%s' "$_pair" | tr '\n' ';')"
  done
  # 只接停机行助手的五口：长跑三口 tools/soak-smp.sh、tools/soak.sh、tools/soak-g3.sh
  # （boot 覆盖与心跳轮询；soak-g3 的时延结算环再一处），tools/bcts-run.sh 的镜像腿
  # （--image：AAVMF 起真盘那一靴的轮询环内与到齐出环后各一处——标记帽缺省 360 秒，
  # 不接则内核停机要等满帽才红、报的还是「标记未到齐」），加命令行形态独立冒烟
  # tools/smoke-cli.sh（启动段、命令段、收尾段三处）。舰队 master 的断言 panic 等致命
  # 停机只停当核，他核续跑、标记与心跳照常到齐，只数标记的门要等满帽才红。不得本地
  # 定义、不得硬拷贝停机行判读、至少调两次（soak-g3 与 smoke-cli 三次）、source
  # markers.sh 恰一次。镜像腿两处调用各在哪个窗口，由 tools/bctsrun/tests/parity_imgexec.rs
  # 的形状钉逐处钉。
  for f in soak-smp.sh soak.sh soak-g3.sh bcts-run.sh smoke-cli.sh; do
    p="$SELF_DIR/$f"
    n=$(grep -cE "^[[:space:]]*(function[[:space:]]+)?kernel_panic_check[[:space:]]*[({]" "$p" || true)
    [ "$n" -eq 0 ] || fail_self "$f 本地定义了 kernel_panic_check（遮蔽 markers.sh 单源——改回调单源助手）"
    n=$(grep -cE 'grep.*(KERNEL PANIC|fatal, halt)' "$p" || true)
    [ "$n" -eq 0 ] || fail_self "$f 硬拷贝停机行判读 ${n} 处（判读单源 = markers.sh 的 kernel_panic_check）"
    case "$f" in soak-g3.sh|smoke-cli.sh) floor=3 ;; *) floor=2 ;; esac
    n=$(grep -cE "^[[:space:]]*kernel_panic_check[[:space:]]" "$p" || true)
    [ "$n" -ge "$floor" ] || fail_self "$f 调 kernel_panic_check ${n} 次（下限 ${floor}）"
    n=$(grep -cE '^[[:space:]]*(source|\.)[[:space:]]+"\$SCRIPT_DIR/markers\.sh"' "$p" || true)
    [ "$n" -eq 1 ] || fail_self "$f source markers.sh ${n} 次（须恰一次——不 source 时助手是 command not found，set -u 的轮询环把它当普通失败吞掉，见行即红面全哑）"
  done
  # 语区钉机查（2026-12-05）：全部冒烟、长跑、镜像腿与探针门脚本顶层必须 `export LC_ALL=C`，
  # 避免 macOS BSD grep/tr 在 UTF-8 语区下遇到串口非法字节漏判标记或截断摘录。
  for f in smoke.sh smoke-smp.sh smoke-image.sh smoke-cli.sh smoke-dpgsoak.sh smoke-lockdep.sh smoke-initfail.sh smoke-x86.sh soak.sh soak-smp.sh soak-g3.sh bcts-run.sh boot-probes.sh; do
    p="$SELF_DIR/$f"
    [ -f "$p" ] || fail_self "语区钉目标脚本缺席：$f"
    LC_ALL=C grep -qE '^export LC_ALL=C([[:space:]]|#|$)' "$p" \
      || fail_self "$f 未在顶层 export LC_ALL=C（BSD grep/tr 在 UTF-8 语区遇串口非法字节会漏判或截断）"
  done
  echo "markers.sh 自检：PASS（裸相 ${#MARKERS[@]} / rootfs ${#ROOTFS_MARKERS[@]} / rx ${#RX_MARKERS[@]} / eco ${#ECO_MARKERS[@]} / arm ${#ARM_MARKERS[@]}；banner 消费 4 脚本各恰一次；canon 零未白名单叠对；行首数组赋值面恰六处（五数组加自检临时表）；见行即红助手四枚牙与 C 语区非法字节腿在位、三消费脚本零本地定义零硬拷贝各至少一调且各 source 本件恰一次，停机行助手与按需调页降级行助手调用数过各脚本下限；长跑三口、bcts 镜像腿与 smoke-cli 只接停机行助手、调用数过下限且各 source 本件恰一次；13 门脚本顶层均钉 export LC_ALL=C）"
fi
