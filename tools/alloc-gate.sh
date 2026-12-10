#!/bin/sh
# alloc-gate.sh —— 帧分配器裸口的文件门（内核小刀第二批）。
#
# 内核的帧分配器裸取口 `mm::frames()` 不取 ALLOC_LOCK，只许在 boot 单线程窗里
# 调用（副核拉起之前的 `rust_main` 体内、ktest、bench）；运行期路径（系统调用、
# 缺页探针、回收排水、遥测）一律走锁版 `with_frames` / `frames_locked` 与 Vmar
# 的 `*_global` 孪生。lockdep 只查取锁次序、不查缺锁；ktest 样本钉的是孪生函数
# 本体与几个系统调用入口——「某个运行期调用点退回裸口」只有这道文本门咬得住。
#
# 判据：kernel/src 下全部 .rs（含未跟踪件——工作树即判，不等 git add）里，裸口
# 的两形态只许出现在 ALLOW 清单与 ALLOW_DIR 之下：
#   - 调用 `frames()`：前一个字符不是标识符字符（`with_frames()`、`xframes()`
#     不算）；不要求 `mm::` 前缀——`use crate::mm::frames;` 之后的裸调同罪；
#   - 函数值 `mm::frames` 不带括号（其后不是 `(`、字母、数字或下划线——
#     `mm::frames_locked` 不算）。
# 别处命中即红，逐处点名。清单里的文件必须存在——删文件不改清单即红（清单
# 不许带死项）。新增 boot 专用文件要调裸口：先登记进 ALLOW 并写明调用窗。
#
# 清单文件里的运行期臂（第二道）：ktest.rs 并不全在单线程窗里——标记行之后的样本
# 由开机块装臂（如多核冒烟相 10 的页表翻搅），在中断解蔽之后才以任务身份跑，与对核
# 同时在动分配器，那里的提交与建表必须走锁版孪生。自 RUNTIME_MARK 标记行起到文件
# 末是这一区（区内只在开机窗里跑的装臂函数一并受管），出现裸口的两形态即红；
# 标记行不在也红（清单不许带死项）。
#
# 用法：bash tools/alloc-gate.sh（退出 0 = 过，1 = 有命中或清单带死项）
#       bash tools/alloc-gate.sh --selftest（合成沙箱夹具，零内核零 git 零 QEMU；
#       改判据、清单或扫描面必跑）
set -u

# boot 专用文件（相对仓库根）：mm.rs 是裸口的定义处；main.rs、bench.rs 与
# sysver.rs 的调用点都在 smp_bringup 之前；ktest.rs 与 ktest/ 之下的样本在
# sched::init 前后的单线程窗里运行——ktest.rs 自 RUNTIME_MARK 起的任务语境样本区
# 除外，那一区另按第二道判。
ALLOW="kernel/src/mm.rs kernel/src/main.rs kernel/src/ktest.rs kernel/src/bench.rs kernel/src/sysver.rs"
ALLOW_DIR="kernel/src/ktest"
# ktest.rs 里运行期任务语境样本区的起始标记行（该行本身不计）。
RUNTIME_MARK='alloc-gate:runtime-arms-begin'
RUNTIME_FILE="kernel/src/ktest.rs"

# 扫一棵树：命中行（仓库相对路径:行号:原文）打到 stdout。
# $1 = 树根。清单外每个 .rs 过两形态的正则。
alloc_gate_scan() {
    ag_root="$1"
    find "${ag_root}/kernel/src" -name '*.rs' -type f 2>/dev/null | LC_ALL=C sort \
        | while IFS= read -r ag_f; do
            ag_rel=${ag_f#"${ag_root}"/}
            case " ${ALLOW} " in *" ${ag_rel} "*) continue ;; esac
            case "${ag_rel}" in ${ALLOW_DIR}/*) continue ;; esac
            ( cd "${ag_root}" && grep -nHIE -e '(^|[^A-Za-z0-9_])frames\(\)' -e 'mm::frames([^(_a-zA-Z0-9]|$)' "${ag_rel}" ) || true
        done
}

# 执法面：$1 = 树根。
alloc_gate_run() {
    ag_root="$1"
    ag_status=0
    ag_dead=""
    for ag_p in ${ALLOW}; do
        [ -f "${ag_root}/${ag_p}" ] || ag_dead="${ag_dead} ${ag_p}"
    done
    [ -d "${ag_root}/${ALLOW_DIR}" ] || ag_dead="${ag_dead} ${ALLOW_DIR}/"
    if [ -n "${ag_dead}" ]; then
        echo "alloc-gate: FAIL: 清单带死项（文件或目录已不存在——删文件须同步改 tools/alloc-gate.sh 的清单）:${ag_dead}" >&2
        ag_status=1
    fi
    ag_mark=$(grep -nF "${RUNTIME_MARK}" "${ag_root}/${RUNTIME_FILE}" 2>/dev/null | head -1 | cut -d: -f1)
    if [ -z "${ag_mark}" ]; then
        echo "alloc-gate: FAIL: 清单带死项（${RUNTIME_FILE} 里没有运行期样本区的标记行 ${RUNTIME_MARK}——标记被删或改名，须同步改 tools/alloc-gate.sh）" >&2
        ag_status=1
    else
        ag_rt=$(grep -nIE -e '(^|[^A-Za-z0-9_])frames\(\)' -e 'mm::frames([^(_a-zA-Z0-9]|$)' "${ag_root}/${RUNTIME_FILE}" 2>/dev/null | awk -F: -v m="${ag_mark}" '$1 > m' || true)
        if [ -n "${ag_rt}" ]; then
            ag_rn=$(printf '%s\n' "${ag_rt}" | wc -l | tr -d ' ')
            echo "alloc-gate: FAIL: 运行期样本区里有帧分配器裸口 ${ag_rn} 处（${RUNTIME_FILE} 自标记行 ${ag_mark} 起——任务语境样本的提交与建表走 *_global 锁版孪生）:" >&2
            printf '%s\n' "${ag_rt}" | sed "s|^|  ${RUNTIME_FILE}:|" >&2
            ag_status=1
        fi
    fi
    ag_hits=$(alloc_gate_scan "${ag_root}")
    if [ -n "${ag_hits}" ]; then
        ag_n=$(printf '%s\n' "${ag_hits}" | wc -l | tr -d ' ')
        echo "alloc-gate: FAIL: 运行期文件里有帧分配器裸口 ${ag_n} 处（运行期一律走 with_frames / frames_locked / *_global 孪生；boot 专用文件须登记进 tools/alloc-gate.sh 的清单）:" >&2
        printf '%s\n' "${ag_hits}" | sed 's/^/  /' >&2
        ag_status=1
    fi
    if [ "${ag_status}" -eq 0 ]; then
        ag_files=$(find "${ag_root}/kernel/src" -name '*.rs' -type f 2>/dev/null | wc -l | tr -d ' ')
        echo "alloc-gate: 过（kernel/src ${ag_files} 个 .rs，清单之外零裸口）"
    fi
    return "${ag_status}"
}

# ---------- --selftest（合成沙箱钉板；跑的是本脚本的沙箱副本） ----------
if [ "${1:-}" = "--selftest" ]; then
    ag_self=$(mktemp -d "${TMPDIR:-/tmp}/berryos-allocgate-selftest.XXXXXX")
    ag_cleanup() { rm -rf "${ag_self}"; }
    trap ag_cleanup EXIT
    ag_r="${ag_self}/root"
    mkdir -p "${ag_r}/tools" "${ag_r}/kernel/src/ktest"
    cp "$0" "${ag_r}/tools/alloc-gate.sh"
    ag_s="${ag_r}/tools/alloc-gate.sh"
    # 清单文件：带裸口也不红（boot 专用）。
    printf 'pub fn frames() -> &mut FrameAllocator { todo!() }\npub fn with_frames<R>(f: impl FnOnce(&mut FrameAllocator) -> R) -> R { todo!() }\n' > "${ag_r}/kernel/src/mm.rs"
    printf 'fn boot() { let fa = mm::frames(); let _ = fa; }\n' > "${ag_r}/kernel/src/main.rs"
    printf 'fn t() { let fa = mm::frames(); let _ = fa; }\n// %s\nfn arm() { mm::with_frames(|fa| { let _ = fa; }); }\n' "${RUNTIME_MARK}" > "${ag_r}/kernel/src/ktest.rs"
    printf 'fn b() { let fa = mm::frames(); let _ = fa; }\n' > "${ag_r}/kernel/src/bench.rs"
    printf 'fn v() -> Option<u8> { let _ = mm::frames(); Some(0) }\n' > "${ag_r}/kernel/src/sysver.rs"
    printf 'use crate::mm::frames;\nfn sample() { let fa = frames(); let _ = fa; }\n' > "${ag_r}/kernel/src/ktest/knives.rs"
    # 运行期文件：锁版与近名不触发。
    for ag_f in syscall vmar vdso dpg heap process sched telemetry; do
        printf 'use crate::mm;\nfn runtime() {\n    mm::with_frames(|fa| { let _ = fa; });\n    let mut g = mm::alloc_lock();\n    let _ = mm::frames_locked(&mut g);\n    let _ = xframes();\n    let _ = my_frames();\n    let _ = mm::with_frames(|fa| fa);\n}\n' > "${ag_r}/kernel/src/${ag_f}.rs"
    done
    ag_legs=0
    ag_fails=0
    ag_leg() {  # ag_leg <名> <期望 rc> <锚:stdout|stderr|-> <pattern> <cmd…>
        ag_name="$1"; ag_want="$2"; ag_face="$3"; ag_pat="$4"; shift 4
        ag_rc=0
        ( "$@" ) > "${ag_self}/out.log" 2>&1 || ag_rc=$?
        ag_legs=$((ag_legs + 1))
        ag_why=""
        [ "${ag_rc}" = "${ag_want}" ] || ag_why="rc 期望 ${ag_want} 实得 ${ag_rc}"
        if [ -z "${ag_why}" ] && [ "${ag_face}" != "-" ] && ! grep -qF "${ag_pat}" "${ag_self}/out.log"; then
            ag_why="输出缺锚「${ag_pat}」"
        fi
        if [ -n "${ag_why}" ]; then
            ag_fails=$((ag_fails + 1))
            echo "alloc-gate selftest 腿红：${ag_name}（${ag_why}）" >&2
            tail -6 "${ag_self}/out.log" >&2
        else
            echo "alloc-gate selftest 腿绿：${ag_name}"
        fi
    }
    ag_run() { sh "${ag_s}"; }

    ag_leg "干净树绿（锁版与近名不误伤；清单文件的裸口不红）" 0 stdout "alloc-gate: 过" ag_run
    # 腿 2：运行期文件里的全名调用红，点名文件。
    printf 'fn bad() { let fa = mm::frames(); let _ = fa; }\n' >> "${ag_r}/kernel/src/syscall.rs"
    ag_leg "运行期全名调用红" 1 stderr "运行期文件里有帧分配器裸口 1 处" ag_run
    ag_leg "全名调用点名 syscall.rs" 1 stderr "kernel/src/syscall.rs:" ag_run
    # 腿 3：use 导入后的裸调红（没有 mm:: 前缀）。
    printf 'use crate::mm::frames;\nfn bad2() { let fa = frames(); let _ = fa; }\n' >> "${ag_r}/kernel/src/vmar.rs"
    ag_leg "导入后裸调红" 1 stderr "kernel/src/vmar.rs:" ag_run
    # 腿 4：函数值形态红（不带括号）。
    printf 'fn bad3(f: fn() -> u8) { let _ = f; pass(mm::frames, 1); }\n' >> "${ag_r}/kernel/src/dpg.rs"
    ag_leg "函数值形态红" 1 stderr "kernel/src/dpg.rs:" ag_run
    # 腿 5：合计计数——全名调用 1 处、导入行加裸调 2 处（导入本身就是把裸口领进运行期
    # 文件）、函数值 1 处。
    ag_leg "命中合计 4 处（导入行计入）" 1 stderr "运行期文件里有帧分配器裸口 4 处" ag_run
    # 腿 6：注释里的裸口同样算命中（文本门不解析语法——注里别写裸口形）。
    printf '// 旧形：mm::frames().alloc()\n' >> "${ag_r}/kernel/src/heap.rs"
    ag_leg "注释里的裸口算命中" 1 stderr "kernel/src/heap.rs:" ag_run
    # 腿 7：新文件不等 git add 即扫（工作树即判）。
    printf 'fn p() { let fa = mm::frames(); let _ = fa; }\n' > "${ag_r}/kernel/src/pager_new.rs"
    ag_leg "新增文件工作树即判" 1 stderr "kernel/src/pager_new.rs:" ag_run
    rm -f "${ag_r}/kernel/src/pager_new.rs"
    # 腿 8：清单死项红（删文件不改清单）。
    rm -f "${ag_r}/kernel/src/sysver.rs"
    ag_leg "清单死项红" 1 stderr "清单带死项" ag_run
    ag_leg "清单死项点名 sysver.rs" 1 stderr "kernel/src/sysver.rs" ag_run
    # 腿 9：全部撤回后绿（清单文件补回、运行期文件写回干净形）。
    printf 'fn v() -> Option<u8> { let _ = mm::frames(); Some(0) }\n' > "${ag_r}/kernel/src/sysver.rs"
    for ag_f in syscall vmar dpg heap; do
        printf 'use crate::mm;\nfn runtime() { mm::with_frames(|fa| { let _ = fa; }); }\n' > "${ag_r}/kernel/src/${ag_f}.rs"
    done
    ag_leg "全部撤回后绿" 0 stdout "alloc-gate: 过" ag_run
    # 腿 10 到 13：清单文件里的运行期样本区——区内裸口红并点名；区内只有锁版形绿；
    # 标记行被删即红；标记行恢复后绿。标记行之前的样本（单线程窗）自腿 1 起就不红。
    printf '// %s\nfn bad_arm() { let fa = mm::frames(); let _ = fa; }\n' "${RUNTIME_MARK}" >> "${ag_r}/kernel/src/ktest.rs"
    ag_leg "运行期样本区里的裸口红" 1 stderr "运行期样本区里有帧分配器裸口 1 处" ag_run
    ag_leg "运行期样本区裸口点名 ktest.rs" 1 stderr "kernel/src/ktest.rs:" ag_run
    printf 'fn t() { let fa = mm::frames(); let _ = fa; }\n// %s\nfn arm() { mm::with_frames(|fa| { let _ = fa; }); }\n' "${RUNTIME_MARK}" > "${ag_r}/kernel/src/ktest.rs"
    ag_leg "运行期样本区只有锁版形绿" 0 stdout "alloc-gate: 过" ag_run
    printf 'fn t() { let fa = mm::frames(); let _ = fa; }\n' > "${ag_r}/kernel/src/ktest.rs"
    ag_leg "标记行被删即红" 1 stderr "运行期样本区的标记行" ag_run
    printf 'fn t() { let fa = mm::frames(); let _ = fa; }\n// %s\nfn arm() { mm::with_frames(|fa| { let _ = fa; }); }\n' "${RUNTIME_MARK}" > "${ag_r}/kernel/src/ktest.rs"
    ag_leg "标记行恢复后绿" 0 stdout "alloc-gate: 过" ag_run
    if [ "${ag_fails}" -ne 0 ]; then
        echo "alloc-gate selftest: FAIL（${ag_legs} 腿，红 ${ag_fails}）" >&2
        exit 1
    fi
    echo "alloc-gate selftest: PASS（${ag_legs} 腿）"
    exit 0
fi

cd "$(dirname "$0")/.."
alloc_gate_run "$(pwd)"
