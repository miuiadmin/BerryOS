// hetero-throttle：按 vCPU 序号给客机的核限速，并能记「别的核被限速睡着时这颗核在哪空转」
// （QEMU TCG 插件；第三版限速 + 空转画像）。
//
// 用途：QEMU 的 virt 机型给不出「快慢不同的核」。异构核（大小核、多档核）的
// 调度决策在仿真上只能靠注入容量表来验，验不了「任务落在小核上真的跑得慢」。
// 本插件按执行时间的份额限速：被限速的虚拟核每结一次账，就在自己的宿主线程上
// 睡够「让出的时间」，长期平均下来这根虚拟核只拿到 cap/1024 的执行时间——与
// 内核算力尺度（0..=1024）同一个口径。不带 cap 时它是一枚按核的指令数、实跑
// 时间与停驻时间的计数器。
//
// 沿革：
// - 第一版（vcpu-throttle.c）把两次回调之间的墙钟都当实跑——虚拟核停在 wfi 里的
//   空闲时间也算进去，限 256/1024 的核实得只有千分之三的执行时间。
// - 第二版（vcpu-throttle2.c）挂空闲与恢复两个回调，停驻时不计账，只按「上一次
//   恢复到这一次回调」的时间算：核一直在跑时份额准（限 256 实得千分之二百五十）；
//   核一小段一小段地跑、每段都没凑满一个 chunk 就又停驻时，前面几段的时间没被
//   计账——限 512/1024 的核实得千分之六百三十三。
// - 第三版（本件）把「上一次结账以来」的实跑时间累在 pending 里，跨停驻保留，
//   凑满一个 chunk 一次结清。
//
// 机制：翻译回调里给每个翻译块挂两条内联计数（块数、指令数，按 vCPU 各记各的
// 记分板）和一条条件回调（块数达到 chunk 才触发），稳态开销只有每块两条加法与
// 一次比较。多线程 TCG 下每个 vCPU 是一根宿主线程，睡的只是这一根。
//
// 参数（-plugin file=hetero-throttle.dylib,arg=…）：
//   cap=<vcpu>:<0..1024>   可重复；没列出的核不限速
//   chunk=<块数>           每多少个翻译块结一次账，缺省 20000
//   profile=<vcpu>         画像：别的核被限速睡着的那段时间里，这颗核每执行若干个翻译块
//                          采一次地址，退出时打最多的那些（配 symbols.py 翻成函数名）
// 插件的输出走模拟器的 plugin 日志口（-d plugin -D <文件>），不带就丢。退出时
// 逐核打一行：块数、指令数、暂停次数、实跑与睡掉的毫秒、执行时间的实得占比、
// 实跑期间每秒指令数；带 profile 时再打若干行「空转画像」：地址、采样数。
//
// 纯数学面（让出多少、怎么解析参数）在同目录的 hetero_math.h，自检脚本也编它。
// 编译：bash tools/hetero/build.sh <输出的动态库路径>（头文件随 Homebrew 的 qemu 包安装）。

#include <inttypes.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>

#include "qemu-plugin.h"

#include "hetero_math.h"

QEMU_PLUGIN_EXPORT int qemu_plugin_version = QEMU_PLUGIN_VERSION;
QEMU_PLUGIN_EXPORT int qemu_plugin_install(qemu_plugin_id_t id,
                                           const qemu_info_t *info,
                                           int argc, char **argv);

#define CAP_SCALE HT_CAP_SCALE
#define MAX_VCPUS HT_MAX_VCPUS

struct vcpu_stat {
    uint64_t cnt;         /* 本段已执行的翻译块数（内联自增，回调里清零） */
    uint64_t insns;       /* 本段已执行的指令数（内联自增，回调里清零） */
    uint64_t total_tb;    /* 累计翻译块数 */
    uint64_t total_insn;  /* 累计指令数 */
    uint64_t pauses;      /* 限速暂停次数 */
    uint64_t slept_ns;    /* 累计睡掉的墙钟纳秒 */
    uint64_t ran_ns;      /* 累计实跑的墙钟纳秒（不含停驻与限速睡眠） */
    uint64_t active_ns;   /* 当前这段实跑的起点；0 = 停驻中 */
    uint64_t pending_ns;  /* 上一次结账以来累下的实跑时间，跨停驻保留 */
    uint64_t idle;        /* 此刻是否停驻（wfi） */
    uint64_t sample_pc;   /* 正在执行的翻译块地址（内联写入，采样回调里读） */
    uint64_t samp;        /* 画像采样计数（内联自增，到阈值的回调里清零） */
};

#define SAMP_CHUNK 2000u
#define PROF_SLOTS 4096u
#define PROF_TOP 24u
struct prof_ent {
    uint64_t pc;
    uint64_t n;
};

static struct prof_ent prof[PROF_SLOTS];
static int profile_vcpu = -1;   /* 被画像的核号；-1 = 不画像 */
static volatile int throttling; /* 有核正在限速睡眠里 */

static struct qemu_plugin_scoreboard *score;
static uint32_t cap_of[MAX_VCPUS]; /* 每核执行时间份额（0..=1024）；1024 = 不限速 */
static uint64_t chunk = 20000;
static int max_cap_vcpu = -1; /* 参数里出现的最大核号 */

static uint64_t now_ns(void)
{
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (uint64_t)ts.tv_sec * 1000000000ull + (uint64_t)ts.tv_nsec;
}

/* 虚核停驻（wfi）：把这一段实跑时间记进账，之后的时间不算。 */
static void idle_cb(qemu_plugin_id_t id, unsigned int vcpu_index)
{
    struct vcpu_stat *st = qemu_plugin_scoreboard_find(score, vcpu_index);
    uint64_t now = now_ns();

    (void)id;
    if (st->active_ns != 0) {
        uint64_t d = now - st->active_ns;

        st->ran_ns += d;
        st->pending_ns += d;
        st->active_ns = 0;
    }
    st->idle = 1;
}

/* 虚核恢复执行：实跑从这里起算。 */
static void resume_cb(qemu_plugin_id_t id, unsigned int vcpu_index)
{
    struct vcpu_stat *st = qemu_plugin_scoreboard_find(score, vcpu_index);

    (void)id;
    st->active_ns = now_ns();
    st->idle = 0;
}

/* 翻译块执行到 chunk 的整数倍时在本核线程上触发：记账 + 按份额让出执行时间。 */
static void chunk_cb(unsigned int vcpu_index, void *userdata)
{
    struct vcpu_stat *st = qemu_plugin_scoreboard_find(score, vcpu_index);
    uint64_t now = now_ns();

    (void)userdata;
    st->total_tb += st->cnt;
    st->total_insn += st->insns;
    st->cnt = 0;
    st->insns = 0;
    if (st->active_ns == 0) {
        /* 恢复回调还没来：从这里起算，这一段先不结账。 */
        st->active_ns = now;
        st->idle = 0;
        return;
    }
    uint64_t d = now - st->active_ns;

    st->ran_ns += d;
    st->pending_ns += d;
    st->active_ns = now;
    uint32_t cap = cap_of[vcpu_index < MAX_VCPUS ? vcpu_index : 0];
    if (cap >= CAP_SCALE || st->pending_ns == 0) {
        return;
    }
    /* 每实跑 pending 纳秒（上一次结账以来的全部实跑时间），让出
     * pending × (1024 − cap) / cap：长期平均恰得 cap/1024 的执行时间。 */
    uint64_t sleep_ns = ht_sleep_ns(st->pending_ns, cap);
    struct timespec req;

    st->pending_ns = 0;
    req.tv_sec = (time_t)(sleep_ns / 1000000000ull);
    req.tv_nsec = (long)(sleep_ns % 1000000000ull);
    st->pauses++;
    throttling = 1;
    while (nanosleep(&req, &req) != 0) {
        /* 被信号打断就接着睡完余下的部分。 */
    }
    throttling = 0;
    st->slept_ns += sleep_ns;
    st->active_ns = now_ns();
}

/* 画像采样：被画像的核每执行 SAMP_CHUNK 个翻译块到这里一次；别的核正睡着就记一笔地址。 */
static void sample_cb(unsigned int vcpu_index, void *userdata)
{
    struct vcpu_stat *st = qemu_plugin_scoreboard_find(score, vcpu_index);
    uint64_t pc = st->sample_pc;

    (void)userdata;
    st->samp = 0;
    if ((int)vcpu_index == profile_vcpu) {
        unsigned h = (unsigned)((pc >> 4) * 2654435761u) & (PROF_SLOTS - 1);

        if (throttling) {
            while (prof[h].n != 0 && prof[h].pc != pc) {
                h = (h + 1) & (PROF_SLOTS - 1);
            }
            if (prof[h].n == 0) {
                prof[h].pc = pc;
            }
            prof[h].n++;
        }
    }
}

static void trans_cb(qemu_plugin_id_t id, struct qemu_plugin_tb *tb)
{
    qemu_plugin_u64 cnt = qemu_plugin_scoreboard_u64_in_struct(score, struct vcpu_stat, cnt);
    qemu_plugin_u64 ins = qemu_plugin_scoreboard_u64_in_struct(score, struct vcpu_stat, insns);

    (void)id;
    qemu_plugin_register_vcpu_tb_exec_inline_per_vcpu(tb, QEMU_PLUGIN_INLINE_ADD_U64,
                                                      cnt, 1);
    qemu_plugin_register_vcpu_tb_exec_inline_per_vcpu(tb, QEMU_PLUGIN_INLINE_ADD_U64,
                                                      ins, qemu_plugin_tb_n_insns(tb));
    qemu_plugin_register_vcpu_tb_exec_cond_cb(tb, chunk_cb, QEMU_PLUGIN_CB_NO_REGS,
                                              QEMU_PLUGIN_COND_GE, cnt, chunk, NULL);
    if (profile_vcpu >= 0) {
        qemu_plugin_u64 samp = qemu_plugin_scoreboard_u64_in_struct(score, struct vcpu_stat, samp);
        qemu_plugin_u64 spc = qemu_plugin_scoreboard_u64_in_struct(score, struct vcpu_stat, sample_pc);

        qemu_plugin_register_vcpu_tb_exec_inline_per_vcpu(tb, QEMU_PLUGIN_INLINE_STORE_U64,
                                                          spc, qemu_plugin_tb_vaddr(tb));
        qemu_plugin_register_vcpu_tb_exec_cond_cb(tb, sample_cb, QEMU_PLUGIN_CB_NO_REGS,
                                                  QEMU_PLUGIN_COND_GE, samp, SAMP_CHUNK, NULL);
        qemu_plugin_register_vcpu_tb_exec_inline_per_vcpu(tb, QEMU_PLUGIN_INLINE_ADD_U64,
                                                          samp, 1);
    }
}

static void exit_cb(qemu_plugin_id_t id, void *userdata)
{
    int n = qemu_plugin_num_vcpus();
    char line[400];
    uint64_t now = now_ns();

    (void)id;
    (void)userdata;
    for (int i = 0; i < n && i < MAX_VCPUS; i++) {
        struct vcpu_stat *st = qemu_plugin_scoreboard_find(score, (unsigned int)i);
        /* 末段没对过时的块数与指令数补进累计；还在实跑的那一截补进实跑时间。 */
        uint64_t tb = st->total_tb + st->cnt;
        uint64_t insn = st->total_insn + st->insns;
        uint64_t ran = st->ran_ns;
        if (st->active_ns != 0 && !st->idle) {
            ran += now - st->active_ns;
        }
        uint64_t share = ran + st->slept_ns;
        unsigned run_permil = share ? (unsigned)(ran * 1000ull / share) : 0;
        uint64_t mips = ran ? insn * 1000000000ull / ran : 0;
        snprintf(line, sizeof(line),
                 "vcpu-throttle: vcpu=%d cap=%u tb=%" PRIu64 " insn=%" PRIu64
                 " pauses=%" PRIu64 " ran_ms=%" PRIu64 " slept_ms=%" PRIu64
                 " exec_permil=%u insns_per_s=%" PRIu64 "\n",
                 i, cap_of[i], tb, insn, st->pauses, ran / 1000000ull,
                 st->slept_ns / 1000000ull, run_permil, mips);
        qemu_plugin_outs(line);
    }
    if (profile_vcpu >= 0) {
        /* 最多的 PROF_TOP 个地址：每轮挑剩余里最大的。表只有几千项，够快。 */
        for (unsigned k = 0; k < PROF_TOP; k++) {
            unsigned best = PROF_SLOTS;
            for (unsigned i = 0; i < PROF_SLOTS; i++) {
                if (prof[i].n != 0 && (best == PROF_SLOTS || prof[i].n > prof[best].n)) {
                    best = i;
                }
            }
            if (best == PROF_SLOTS) {
                break;
            }
            snprintf(line, sizeof(line), "hetero-spin: vcpu=%d pc=0x%016" PRIx64 " samples=%" PRIu64 "\n",
                     profile_vcpu, prof[best].pc, prof[best].n);
            qemu_plugin_outs(line);
            prof[best].n = 0;
        }
    }
}

QEMU_PLUGIN_EXPORT int qemu_plugin_install(qemu_plugin_id_t id,
                                           const qemu_info_t *info,
                                           int argc, char **argv)
{
    for (int i = 0; i < MAX_VCPUS; i++) {
        cap_of[i] = CAP_SCALE;
    }
    for (int i = 0; i < argc; i++) {
        if (strncmp(argv[i], "cap=", 4) == 0) {
            if (ht_parse_cap(argv[i] + 4, cap_of, &max_cap_vcpu) != 0) {
                qemu_plugin_outs("hetero-throttle: bad arg (want cap=<vcpu>:<0..1024>)\n");
                return -1;
            }
        } else if (strncmp(argv[i], "chunk=", 6) == 0) {
            char *end = NULL;
            long c = strtol(argv[i] + 6, &end, 10);
            if (end == argv[i] + 6 || *end != '\0' || c <= 0) {
                qemu_plugin_outs("hetero-throttle: bad arg (want chunk=<n>)\n");
                return -1;
            }
            chunk = (uint64_t)c;
        } else if (strncmp(argv[i], "profile=", 8) == 0) {
            char *end = NULL;
            long v = strtol(argv[i] + 8, &end, 10);
            if (end == argv[i] + 8 || *end != '\0' || v < 0 || v >= MAX_VCPUS) {
                qemu_plugin_outs("hetero-throttle: bad arg (want profile=<vcpu>)\n");
                return -1;
            }
            profile_vcpu = (int)v;
        } else {
            qemu_plugin_outs("hetero-throttle: unknown arg\n");
            return -1;
        }
    }
    if (profile_vcpu >= info->system.smp_vcpus) {
        qemu_plugin_outs("hetero-throttle: profile names a vcpu beyond -smp\n");
        return -1;
    }
    if (max_cap_vcpu >= info->system.smp_vcpus) {
        qemu_plugin_outs("vcpu-throttle: cap names a vcpu beyond -smp\n");
        return -1;
    }
    score = qemu_plugin_scoreboard_new(sizeof(struct vcpu_stat));
    qemu_plugin_register_vcpu_tb_trans_cb(id, trans_cb);
    qemu_plugin_register_vcpu_idle_cb(id, idle_cb);
    qemu_plugin_register_vcpu_resume_cb(id, resume_cb);
    qemu_plugin_register_atexit_cb(id, exit_cb, NULL);
    return 0;
}
