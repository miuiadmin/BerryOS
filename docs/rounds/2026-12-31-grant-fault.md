### 方向 9 授权冷靴的时钟与首故障（2026-12-31）

[#455 首轮 ARM64](https://github.com/miuiadmin/BerryOS/actions/runs/52904443271/job/163786757499) 在 `denied.log` 的 275 行报 `KERNEL PANIC`，原件 SHA-256 `38efce667464066233a7153a1772ee7ffcf9822d88f3b3d5b49790bc4029d6e4`。`FAST` 与 `INTENT` 已过；`kernel/src/main.rs:6155` 的 `ai_demo` 实测 `min1=9654 min2=21342` 超过两倍，尚未到应用授权。该头原参数在本机两轮六靴成功，重跑转绿不等于消除这个时钟变量。

按[测试策略](../测试策略-v1.0.md)的时序断言纪律，只在 `python3 -B tools/smoke-app-grants.py --output OUT` 的三个直启用例设 TCG `-icount shift=1,sleep=off`。未改内核自检、2 倍上限、EFI 路径或其它借用 `boot()` 的调用者。轮询与停机后的最终回执共用首故障检查，输出取首个命中及后续至多四行、最多 768 个输入字节，转义控制字符。即使故障晚于正确的 `APPUI`，也不算通过。

`83d47354f` 直启一轮三靴通过：常规 9 个 GUI 应用，越权 MMS 仅报 `fs denied`，同名换包 TERMINAL 仅报 `content denied`，后两者均为 8 个 GUI 应用；串口 SHA-256 前缀依次为 `1353ded2ed5e72d9`、`5485842777220f8a`、`6e6746b6e00837de`。三靴均保留 `FAST`、`INTENT`、`AIDEMO`，最小计时分别为 10419/11868、10419/11868、10439/11901。第二轮启动前磁盘保护中止，不计通过。`--self-test` 纳入 `just test-host`，覆盖六种正常回执和 48 条早发/迟发故障；另用原始失败字节确认诊断带出 `ai_demo` 和位置。
