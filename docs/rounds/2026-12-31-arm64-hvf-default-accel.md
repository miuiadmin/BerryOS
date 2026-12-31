### 方向 6.11 ARM64 本地腿默认 HVF：统一 accel 助手与回退（2026-12-31）

本片把本地 Darwin arm64 的 ARM64 QEMU 加速器收敛到一个共享选择器
`tools/arm64_accel.py`。`auto` 在 Darwin arm64 首选 HVF，在 Linux arm64 有
`/dev/kvm` 时首选 KVM，其他环境回落 TCG；`CI=true` 和显式 `--accel tcg`
保持 TCG。HVF 的默认腿在 spawn 失败或未到既有 boot-ready 判据时自动重建命令
回退 TCG，回退原因、候选序列和每腿墙钟写入 JSON receipt。显式 `--accel hvf`
保持严格，便于定位宿主 HVF 问题。

本轮续跑还收紧了两个本地工具边界：带 `-icount` 的产品腿通过
`with_fallback(..., needs_icount=True)` 在启动前直接选 TCG（receipt 记
`accel_reason=icount`，不先启动必失败的 HVF）；HVF 失败后的 TCG 重试先清理该
产品输出子目录再重建，receipt 保留两次 `accel_attempts` 与
`accel_fallback_reason`。这两项只改宿主工具，不动内核、ABI、fw_cfg 或来宾判定器。

#### 统一命令面

- `tools/smoke-desktop-rt.py`、`tools/smoke-desktop-steady.py`、
  `tools/smoke-svcctl-reload.py`、`tools/smoke-desktop-online.py`、
  `tools/smoke-desktop-prod-install.py` 和 `tools/smoke-product-ready.py` 的
  QEMU argv 都经同一 `configure()`；不再保留 per-script `-cpu host`、`-accel`
  或 `opt/berry/accel` 复制逻辑。
- `tools/berry/src/qemu.rs` 与 `run_desktop.rs` 使用同一选择语义；
  `berry run --product qemu-virt-rich --accel auto` 在 ready 失败时留下失败尝试
  并以 TCG 重启，最终 `run-desktop.v1` receipt 记录 `accel_attempts`。
- `just run`、`just run-smp`、`just run-rootfs`、`just run-release` 的 `ACCEL`
  变量改由 `tools/arm64_accel.py --resolve auto` 解析，并继续只在硬件加速档
  注入 `opt/berry/accel`；`just smoke` 和 CI 的确定性 TCG 入口不变。
- `opt/berry/accel` 的语义保持原约定：HVF/KVM 注入现有键，TCG 有意缺席，
  以便来宾保留完整 FPSR 断言；没有新增 fw_cfg key、内核、ABI 或 wire。

#### `-icount` 约束与输出清理

`smoke-product-ready.py` 的 desktop/rich 形态含 `-icount shift=1,sleep=off`，
因此 `auto` 直接发出 TCG 命令（`-cpu cortex-a72 -accel tcg`），不制造一次
「HVF 启动后再失败」的假回退。headless/watch 仍按普通 `auto` 规则先试 HVF；
watch 的 HVF 失败后实测清目录并 TCG 重试成功。`arm64_accel --self-test`
与 Python `py_compile` 均 PASS。

#### 可执行验收

```sh
python3 -B tools/arm64_accel.py --self-test
python3 -B tools/smoke-desktop-rt.py --output OUT/desktop-rt --accel auto
python3 -B tools/smoke-desktop-rt.py --output OUT/desktop-rt-tcg --accel tcg
python3 -B tools/smoke-desktop-steady.py --output OUT/desktop-steady --accel auto
python3 -B tools/smoke-desktop-steady.py --output OUT/desktop-steady-tcg --accel tcg
python3 -B tools/smoke-product-ready.py --output OUT/product-ready --accel auto
python3 -B tools/smoke-product-ready.py --output OUT/product-ready-tcg --accel tcg
```

当前已观察的静态回执：`arm64_accel self-test PASS`；desktop steady boundary
self-test 15/15 mutation PASS；desktop rollback self-test 38 source + 64 receipt
mutation PASS；desktop-online self-test 3 mutations PASS；desktop-prod-install
self-test 5 mutations PASS；Berry Rust `qemu::weak_face_tests` 12/12 PASS（含
explicit HVF strict、candidate policy 和现有 fw_cfg tests）。这些结果只证明本树
的 helper/静态合同，不替代 QEMU 启动证据。

#### 三腿实靴回执（本轮窗口）

| leg | HVF | TCG | verdict 对照 | 墙钟 |
|---|---|---|---|---|
| desktop-rt（修复后复跑） | PASS，`accel_wall_seconds=99.141`，raw SHA-256 `3e2af792436a47d355ba07b4be573509081a4edc516f4d023e0b2010c527dfd6` | PASS，`accel_wall_seconds=247.848`，raw SHA-256 `40a4229a356a19ed9e4a248e3e5411ed354c7fed5c5ffef4d3f600fb5ef50eb5` | PASS：两腿均 `rounds=2`、`terms=[4,4]`、序列同构 | HVF 99.141s / TCG 247.848s |
| desktop-steady | PASS，`accel_wall_seconds=87.248`，raw SHA-256 `3e03e665c2b982a1e927108ecba57f5dfbeebabc8a539a3ef02c5cfb779c35b4` | PASS，`accel_wall_seconds=154.581`，raw SHA-256 `df0582afe105406f887feab69719f47517d85ff12ef5a2c7ac5281fb1870078d` | PASS：两腿 `steady_state=true`、`terms=5`、`normal_boot_drift=zero`；均如实带 `env_blocked=wmsub/handoff fresh-vars drift: CI self-report` | HVF 87.248s / TCG 154.581s |
| product-ready headless（auto） | PASS，`accel=hvf`、`accel_wall_seconds=30.365`，原串口摘要抄录长度异常，已撤下 | —（未触发回退） | PASS（产品状态仍为预期 `UNREADY/PROBE_FAILED`，不是 READY 声称） | 30.365s |
| product-ready watch（auto） | 首次 FAIL，`accel_wall_seconds=9.211`，reason=`bsh sysinfo differs from plan/stamp` | PASS，`accel_wall_seconds=9.961`，serial SHA-256 `6a606cd1b98d1370308ea0cd27567a05d3c2b873f6cf2e46abd02747b7f509f0` | PASS：清目录后回退；最终 `UNREADY/MISSING_REQUIRED_SVC`，`accel_attempts` 两项齐全 | HVF 9.211s + TCG 9.961s |
| product-ready rich（auto，`-icount`） | 未尝试（策略直接选 TCG，`accel_reason=icount`） | FAIL：同 main 基线 `fa_ping/fa_pong` KERNEL PANIC（`EAGAIN -11` / `ETIMEDOUT -110`） | `NOT_PROVEN`；不是本片引入，见下方基线复核 | — |

> watch 行的原始 receipt 记录为 `accel_wall_seconds=9.961`、上述完整 raw SHA-256；
> 结论只采信 `accel_attempts` 与 `serial_sha256`，不把 `UNREADY` 改写为 READY。

实靴阶段必须使用同一镜像和同一固件变量副本，分别保存 `accel`、
`accel_attempts`、`accel_fallback_reason`（如有）、`accel_wall_seconds`、原始
serial SHA-256 与既有 PASS/FAIL 标记序列；只有两腿序列逐项一致才把 verdict 对照
记为 PASS。当前不把历史 TCG 记录挪作本轮观察。

本轮在可用宿主窗口（构建前余量约 65GiB，腿阶段余量约 63–64GiB）完成 clean
`just build`、`just image-product qemu-virt-rich`、`just verify-product-image
qemu-virt-rich`；rich 盘 SHA-256 为
`55e01ad6ecae4117f2241e9aa3a5518465d4a2a51568867b63ddf3483bd25629`，几何与
四件源件对账 PASS。为 product-ready 另跑了 release/headless/watch 前置构建，
并在恢复 helper 修改前以 clean tree 生成 release kernel，避免把 dirty banner
误当客机回执。

#### `fa_ping/fa_pong` 基线复核

临时移除本片 helper 改动，直接执行 `origin/main` 的
`tools/smoke-product-ready.py`，同一 AAVMF code/vars、同一 release kernel、同一
`-icount shift=1,sleep=off` rich 命令；origin/main 也命中完全相同的
`fa_ping: wait poll ... -EAGAIN (-11)` 与 `fa_pong: wait READABLE ... -ETIMEDOUT
(-110)`，随后同一 `STUCK-W pi_client`。因此这条是
**pre-existing on main under -icount (guest frame-anchor timing)**，本片仅记
`NOT_PROVEN`，不把它归因于 HVF/TCG helper。

#### 边界

- CI、`just smoke`、`smoke-*.sh` 的确定性 TCG 入口保持原样；本片只改变本地
  ARM64 QEMU legs 的 `auto` 默认和回退，不改 CI 加速器。
- 本片未动 kernel、ABI、fw_cfg 键名、来宾判定器、产品镜像格式或固件文件内容。
- 真机、VMware/VirtualBox、非 Darwin arm64 HVF、QEMU 旧版本行为和未列出的
  ARM64 smoke 仍是 `NOT_PROVEN`；没有在本轮运行的 QEMU 腿一律 `NOT_RUN`。
- rich 镜像一次构建和 HVF/TCG 三腿对照需要稳定的磁盘窗口（全程 >=3 GiB）；
  构建后必须立即删除 `cargo-target`，再运行静态 gates 并清理 `out/` 等临时件。

#### 复核修正（批 #21 独立复核）

回退触发面收紧；上表与上文为落地时的历史观察，不改写：

- `arm64_accel.with_fallback` 不再 catch-all `Exception`。只有
  `arm64_accel.BackendUnavailable` 与各腿自身的 `BootTimeout`（启动窗口到期）
  进入下一候选；guest PANIC、契约断言、`bsh sysinfo differs from plan/stamp`
  等 `ValueError`/`AssertionError` 在首次尝试即原样抛出。各 smoke 改用
  `arm64_accel.require_running` 按 QEMU 退出码分类：`-no-reboot` 下 rc=0 是来宾
  复位/关机（来宾判定，不回退），非零退出才是后端不可用。显式 `--accel hvf`
  单候选严格；`needs_icount` 直接 TCG；`CI=true` 的纯 `auto` 固定 TCG
  （`BERRY_ACCEL`/`ACCEL` 显式请求仍优先，与 Rust `choose_accel` 同序）。
- 因此上表 product-ready watch 行「HVF 首次 FAIL（sysinfo 偏差）→ TCG PASS」
  在新策略下记为 FAIL，不再被回退掩盖；该行只作历史观察保留。
  `smoke-desktop-prod-install.py` 启动循环在窗口内先看来宾失败行，不再把它拖成
  启动窗口超时。
- `smoke-product-ready.py` 不再 `rmtree` 产品目录：TCG 重试前把首轮目录改名为
  `<product>.failed-<accel>` 保留 `serial.log`，只动本次 `--output` 新树。
  `berry run-desktop` 同理把首轮 `serial.log`/`qemu.log` 改名为
  `serial.failed-<accel>.log`/`qemu.failed-<accel>.log`；严格失败也写
  `run-desktop.json`（`status=FAIL` + `accel_attempts`）。
- `berry run-desktop`：`wait_ready` 按 `NotReady` 分类——serial 上出现
  `KERNEL PANIC`/`EXC panic` 或 QEMU 以 0 退出为来宾判定，严格失败；QEMU 非零
  退出/spawn 失败为后端不可用，窗口到期且无来宾判定，后两者才回退 TCG。
- 自测：`arm64_accel --self-test` 覆盖 `CI`/`BERRY_ACCEL`/`ACCEL` 污染与还原、
  显式 hvf 严格、`BackendUnavailable`/`BootTimeout` 回退、来宾错误不回退、
  `require_running` 三分类，`wall_seconds` 不再钉 `0.0`；Rust
  `run_desktop::tests::only_host_side_failures_retry_tcg` 钉回退分类。本树只跑
  Python 静态/host 自测（`py_compile`、各 smoke `--help`、desktop-online 与
  product-ready `--self-test`）；Rust 编译与 QEMU 腿由集成侧重跑。

#### 合批复核

`daefdb89f` 对应 Berry CLI 宿主 `cargo nextest` 487/487，安装探针 5 项变异通过。`04726c25e` 补齐五个共用日志路径的 Python 探针：回退前保留 `.failed-hvf.log`，产品就绪探针保留首轮目录。`BootTimeout` 与普通 I/O 超时分开，已见 panic、`LAUNCH ok`、`READY_DIAG` 或 `bsh>` 的后续超时不重试；`arm64_accel.py --self-test` 覆盖五种串口前缀、首轮日志回读和普通 socket 超时。`smoke-product-ready.py --self-test`、`smoke-desktop-online.py --self-test` 及 steady-boundary 15 项变异通过。上表是隔离片的实测，不作为合批后 watch/rich 已通过的证据。
