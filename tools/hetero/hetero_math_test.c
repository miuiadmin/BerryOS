// hetero_math_test.c —— hetero_math.h 的边界自检（由 selftest.sh 编出来跑；零依赖）。
#include <stdio.h>
#include <string.h>

#include "hetero_math.h"

static int fails;

#define CHECK(cond)                                                       \
    do {                                                                  \
        if (!(cond)) {                                                    \
            printf("FAIL %s:%d %s\n", __FILE__, __LINE__, #cond);         \
            fails++;                                                      \
        }                                                                 \
    } while (0)

int main(void)
{
    /* 让出时间：份额的一半让一倍，四分之一让三倍；不限速与没实跑都是零。 */
    CHECK(ht_sleep_ns(1000, 1024) == 0);
    CHECK(ht_sleep_ns(0, 256) == 0);
    CHECK(ht_sleep_ns(1000, 512) == 1000);
    CHECK(ht_sleep_ns(1000, 256) == 3000);
    CHECK(ht_sleep_ns(1000, 1) == 1000 * 1023);
    CHECK(ht_sleep_ns(1000, 1023) == 0); /* 1000 × 1 / 1023 向下取整 */
    CHECK(ht_sleep_ns(1023, 1023) == 1);
    /* 大数不溢出：实跑一小时（纳秒）限到 1。 */
    CHECK(ht_sleep_ns(3600000000000ull, 1) == 3600000000000ull * 1023);

    /* 参数解析：正形、边界与各种坏形（坏形什么都不写）。 */
    uint32_t cap_of[HT_MAX_VCPUS];
    int max_vcpu = -1;

    for (int i = 0; i < HT_MAX_VCPUS; i++) {
        cap_of[i] = HT_CAP_SCALE;
    }
    CHECK(ht_parse_cap("1:256", cap_of, &max_vcpu) == 0);
    CHECK(cap_of[1] == 256 && max_vcpu == 1);
    CHECK(ht_parse_cap("0:1", cap_of, &max_vcpu) == 0);
    CHECK(cap_of[0] == 1 && max_vcpu == 1);
    CHECK(ht_parse_cap("63:1024", cap_of, &max_vcpu) == 0);
    CHECK(cap_of[63] == 1024 && max_vcpu == 63);
    CHECK(ht_parse_cap("64:512", cap_of, &max_vcpu) == -1); /* 核号越界 */
    CHECK(ht_parse_cap("2:0", cap_of, &max_vcpu) == -1);    /* 份额为 0 */
    CHECK(ht_parse_cap("2:1025", cap_of, &max_vcpu) == -1);
    CHECK(ht_parse_cap("2:-1", cap_of, &max_vcpu) == -1);
    CHECK(ht_parse_cap("2:abc", cap_of, &max_vcpu) == -1);
    CHECK(ht_parse_cap("2:512x", cap_of, &max_vcpu) == -1);
    CHECK(ht_parse_cap("2", cap_of, &max_vcpu) == -1);
    CHECK(ht_parse_cap(":512", cap_of, &max_vcpu) == -1);
    CHECK(ht_parse_cap("x:512", cap_of, &max_vcpu) == -1);
    CHECK(ht_parse_cap("", cap_of, &max_vcpu) == -1);
    CHECK(cap_of[2] == HT_CAP_SCALE && max_vcpu == 63); /* 坏形没写 */

    if (fails == 0) {
        printf("hetero_math_test ok\n");
        return 0;
    }
    return 1;
}
