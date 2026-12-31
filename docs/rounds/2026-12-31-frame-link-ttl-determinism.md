### 方向 34 测试加固：frame-link TTL 判据去竞争化（2026-12-31）

本片保持 `250ms` TTL 与「受理前不过期、过期后撤回」不变量不变，只把判定时钟和取样顺序收成客机时钟快照。背景失败回执为 PR #452 的 TCG 竞态：`sends=3 pm=5 matched=5 timely=2 boosts=0 max_rejected=1 first_reject=expired stamp=25152993584 age_ns=250100352 over_ttl_ns=100352 to_sample_ns=250003392`；其中真正越界的比较是 receiver 的 `stamp` 与 `berry-power` drain 取到的 guest `now`，不是宿主 verifier 的 wall clock。该数字来自既有失败上下文，未冒充本轮观测。

#### 实施

- `berry-pwproto::frame::TTL_NS` 成为 TTL 单源；`Feedback::drain_at` 接收每轮唯一 guest-clock sample，所有 packet 的 `try_accept` 与 `misses` 都使用该 sample，生产循环与 util sample 共用 `t`。
- probe 回执追加 `BFR SAMPLE ... age_ns=... margin_ns=...`；先遇到 expired、后续有效包时只记录 `BFR SAMPLE RETRY ... phase=guest-clock`，不重启 boot、不重试 display path。宿主 verifier 只按 guest timestamp 生成 before/after schedule，并以同轮 guest commit lag 计算实测 jitter；margin 小于实测 jitter 直接失败，不使用固定 100µs 宽容。
- TCG QEMU 参数固定为 `-accel tcg -icount shift=0,sleep=off`；HVF/KVM 保持 native clock，不混入 `-icount`。

#### 本轮回执

提交 `3210cf5c3ebd8101eb00c5340ad12ef9f3d2f003`（milestone `wip(slice): make frame-link TTL sampling deterministic`）。宿主 `frame-probe` 单测 `5/5`、no-feature 单测 `3/3`、`python3 -B tools/smoke-frame-link.py --self-test`（26 negative fixtures、guest-clock schedule、retry receipt、TCG/HVF argv self-check）均 PASS。

同一提交、同一固件（SHA-256 `67b319d14dc0d20333950b22df5732c8f1a5d39de22208783341be2f9052d3c0`）下，TCG 连续三跑均 PASS：

| leg | receive age | accepted margin | release over TTL | measured jitter | retry |
|---|---:|---:|---:|---:|---:|
| `frame-link-tcg-1` | 226358384ns | 23641616ns | 41248544ns | 0ns | 0 |
| `frame-link-tcg-2` | 226358416ns | 23641584ns | 41248480ns | 0ns | 0 |
| `frame-link-tcg-3` | 226358400ns | 23641600ns | 41248512ns | 0ns | 0 |

三腿 `guest_clock=icount-shift=0,sleep=off`、`kernel/initrd/services` 摘要一致；每腿均观察到 `BFR TX` ×3、`BFR PM` 受理与过 TTL 撤回、`BFR CLIENT` ×3、`BFR workload complete`。完整回执保留在 `out/logs/frame-link-tcg-{1,2,3}/`，对应 serial SHA-256 前缀分别为 `ced7ed7d1c704c17`、`7def34ffdf576d04`、`52a61fd20c0f61a9`。

显式 HVF leg 也已尝试一次；QEMU 在 `FPING` 后触发既有 HVF FPSR incompatibility：`KERNEL PANIC at kernel/src/ktest.rs:4321:9: FP：MAIN 的 FPSR 未恢复`，未产生 BFR workload，不把该腿记为 TTL PASS。shared accelerator helper/fw_cfg 诊断跳过尚未在本分支，故 HVF 结论为 `NOT_PROVEN/NOT_RUN`（原因：现有 FPSR panic）。

#### 边界

- 本片不改变 frame protocol wire、TTL 数值、boost/withdraw 策略或 invariant；只固定 guest-clock sampling，并把 sampling-only retry 变成可见证据。
- TCG 证据来自本机 QEMU 11.2.0/`-icount shift=0,sleep=off`；HVF、KVM、真机、CI runner 及未列出的负载环境均未被本片证明。
- `out/logs/frame-link-tcg-{1,2,3}/` 是本轮观测证据；其它生成物在收尾前清理，不能把旧日志或预烘镜像当成本轮 PASS。
