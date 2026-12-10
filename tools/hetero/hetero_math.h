// hetero_math.h —— 限速插件的纯数学面（无 QEMU 依赖；插件与自检共用同一份）。
#ifndef HETERO_MATH_H
#define HETERO_MATH_H

#include <stdint.h>
#include <stdlib.h>

#define HT_CAP_SCALE 1024u
#define HT_MAX_VCPUS 64

/* 让出的纳秒：实跑 ran × (1024 − cap) / cap——长期平均恰得 cap/1024 的执行时间。
 * cap ≥ 1024（不限速）或 ran 为 0 时为 0。 */
static inline uint64_t ht_sleep_ns(uint64_t ran, uint32_t cap)
{
    if (cap >= HT_CAP_SCALE || ran == 0) {
        return 0;
    }
    return (uint64_t)((__uint128_t)ran * (HT_CAP_SCALE - cap) / cap);
}

/* 解析 cap=<vcpu>:<0..1024>：成功返回 0，写 cap_of[vcpu]，并把 max_vcpu 抬到不小于 vcpu；
 * 形状不对、核号越界、份额不在 1..=1024 返回 -1，什么都不写。 */
static inline int ht_parse_cap(const char *s, uint32_t *cap_of, int *max_vcpu)
{
    char *end = NULL;
    long v = strtol(s, &end, 10);
    long c;
    const char *cs;

    if (end == s || *end != ':' || v < 0 || v >= HT_MAX_VCPUS) {
        return -1;
    }
    cs = end + 1;
    c = strtol(cs, &end, 10);
    if (end == cs || *end != '\0' || c <= 0 || c > (long)HT_CAP_SCALE) {
        return -1;
    }
    cap_of[v] = (uint32_t)c;
    if ((int)v > *max_vcpu) {
        *max_vcpu = (int)v;
    }
    return 0;
}

#endif /* HETERO_MATH_H */
