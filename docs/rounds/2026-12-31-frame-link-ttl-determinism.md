### 方向 6.11 配套验证：frame-link TTL 取样及撤回（2026-12-31）

本片保持 `250ms` TTL 与「受理前不过期、过期后撤回」不变量不变，只把判定时钟和取样顺序收成客机时钟快照。背景失败回执为 PR #452 的 TCG 竞态：`sends=3 pm=5 matched=5 timely=2 boosts=0 max_rejected=1 first_reject=expired stamp=25152993584 age_ns=250100352 over_ttl_ns=100352 to_sample_ns=250003392`；其中真正越界的比较是 receiver 的 `stamp` 与 `berry-power` drain 取到的 guest `now`，不是宿主 verifier 的 wall clock。该数字来自既有失败上下文，未冒充本轮观测。

#### 实施

- `berry-pwproto::frame::TTL_NS` 规定 250 ms。`Feedback::drain` 在每次实际收包后取时，排空后再判 `misses`，`commit_floor` 在非零写前复核。初版共用 util 样本的做法已经移除，以下初版实测表只保留作对照。
- probe 回执追加 `BFR SAMPLE ... age_ns=... margin_ns=...`；先遇到 expired、后续有效包时只记录 `BFR SAMPLE RETRY ... phase=guest-clock`，不重启 boot、不重试 display path。宿主 verifier 只按 guest timestamp 生成 before/after schedule，并以同轮 guest commit lag 计算实测 jitter；margin 小于实测 jitter 直接失败，不使用固定 100µs 宽容。
- TCG QEMU 参数固定为 `-accel tcg -icount shift=0,sleep=off`；HVF/KVM 保持 native clock，不混入 `-icount`。

#### 初版回执（取时已替换，零 jitter 不是最终证据）

提交 `3210cf5c3ebd8101eb00c5340ad12ef9f3d2f003`（milestone `wip(slice): make frame-link TTL sampling deterministic`）。宿主 `frame-probe` 单测 `5/5`、no-feature 单测 `3/3`、`python3 -B tools/smoke-frame-link.py --self-test`（26 negative fixtures、guest-clock schedule、retry receipt、TCG/HVF argv self-check）均 PASS。

同一提交、同一固件（SHA-256 `67b319d14dc0d20333950b22df5732c8f1a5d39de22208783341be2f9052d3c0`）下，TCG 连续三跑均 PASS：

| leg | receive age | accepted margin | release over TTL | measured jitter | retry |
|---|---:|---:|---:|---:|---:|
| `frame-link-tcg-1` | 226358384ns | 23641616ns | 41248544ns | 0ns | 0 |
| `frame-link-tcg-2` | 226358416ns | 23641584ns | 41248480ns | 0ns | 0 |
| `frame-link-tcg-3` | 226358400ns | 23641600ns | 41248512ns | 0ns | 0 |

三腿 `guest_clock=icount-shift=0,sleep=off`、`kernel/initrd/services` 摘要一致；每腿均观察到 `BFR TX` ×3、`BFR PM` 受理与过 TTL 撤回、`BFR CLIENT` ×3、`BFR workload complete`。初版 serial SHA-256 前缀分别为 `ced7ed7d1c704c17`、`7def34ffdf576d04`、`52a61fd20c0f61a9`。

显式 HVF leg 也已尝试一次；QEMU 在 `FPING` 后触发既有 HVF FPSR incompatibility：`KERNEL PANIC at kernel/src/ktest.rs:4321:9: FP：MAIN 的 FPSR 未恢复`，未产生 BFR workload，不把该腿记为 TTL PASS。shared accelerator helper/fw_cfg 诊断跳过尚未在本分支，故 HVF 结论为 `NOT_PROVEN/NOT_RUN`（原因：现有 FPSR panic）。

#### 边界

- 本片不改变 frame protocol wire、TTL 数值、boost/withdraw 策略或 invariant；只固定 guest-clock sampling，并把 sampling-only retry 变成可见证据。
- TCG 证据来自本机 QEMU 11.2.0/`-icount shift=0,sleep=off`；HVF、KVM、真机、CI runner 及未列出的负载环境均未被本片证明。
- 日志与磁盘只用于本地复核，验毕回收。另机重跑必须新建输出目录并绑定实际提交。

#### 批 #21 集成复核补记

上表是原提交的历史回执。原实现把收包前的 util 时刻同时用作 `rx` 和写回时刻，故表中 `0ns` 不能证明真实提交延迟为零。集成修正恢复逐包 `recv` 成功后的单调钟取样，排空后再判有效性；非零写回前再验一次，若已失效则不发写口、不记受理，探针明确报错。`0x66` 返回后、打印前另读 `at`。仍为 `250ms`（等号有效），未改 wire、发送次数、每拍最多 8 包或退避策略。

新靴逐项对拍 `PM` 与 `SAMPLE` 的 stamp、时刻、年龄、余量及原接收年龄；`before_ns` / `after_ns` 取实际非零 ACK 和紧随其后的零值撤回 ACK，满足 `before_ns <= deadline_ns < after_ns`。`measured_jitter_ns` 取同靴非零写的最大 `at - rx`，不计撤回；全零无可测间隔或接收余量不足均失败。仅一次有时间证据的 `expired` 可关联下一次真实发送：`RETRY` 必须指向新包的 `rx`，该包须有对应的非零受理和过期撤回，`fr` 累计计数逐行核对。没有重启、重发或宽限。旧回执复验仍核对原日志摘要、提交与历史字段，不代替新靴。

默认 TCG `-icount shift=0,sleep=off`；显式 HVF/KVM 走 `arm64_accel.configure` 设置 `opt/berry/accel`，不用 `-icount`。本次独立复核限宿主 verifier、加速器自测、`berry-power` 双配置与帧协议单测及二进制类型检查；未造盘、未启动 guest，合批实靴另验。

#### 合批三次冷启动（最终取时）

`04726c25e074cd9d13de0e65dbb81adcc16fce44`：`just build build-boot` 后，三次 `python3 -B tools/smoke-frame-link.py --accel tcg --output "$OUT"` 各自新建目录；逐靴以 `--verify "$OUT/serial.log" --receipt "$OUT/receipt.json" --commit "$(git rev-parse HEAD)"` 重算。固件、内核、基座、诊断 INITRD、三件服务/客户端及诊断盘摘要逐项一致。盘 SHA-256 `aad5cc1c011ab5713075a5779544239dc836c6307de7a53bbf5a9bddb2f836b3`，固件 `67b319d14dc0d203…`，TTL 250,000,000 ns，三靴均未重试。以下单位 ns：

| 串口 SHA-256 前缀 | 接收年龄 | 非零 ACK | 截止点 | 撤回 ACK | 最大接收到 ACK 间隔 |
|---|---:|---:|---:|---:|---:|
| `63af625621d1fbac` | 149998784 | 24578706288 | 24678698800 | 24779665488 | 9552 |
| `a5646dd232cff1a4` | 149998784 | 24583307552 | 24683300064 | 24784266672 | 9552 |
| `32ccc4b496f312b6` | 149998784 | 24578724064 | 24678716576 | 24779683264 | 9552 |

第三靴曾在启动前因宿主负载高暂缓，且一次装配因提前清理 `drivers/cargo-target` 缺 `gui-inputd`。重跑 `just build` 并确认内核与基座摘要一致后才启动；上述未开机尝试不计入三靴。`just image-product qemu-virt-rich` 与 `just verify-product-image qemu-virt-rich` 同提交通过（原盘 `4f5495a703a5caaf…`）；这是装配证据，非产品 READY。
