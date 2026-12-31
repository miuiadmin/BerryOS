### 方向 1.7 三产品启动快照、Watch 专用内核与启动自检同步（2026-12-31）

**判据**：产品合同、实际内核、INITRD、串口 `READY_DIAG`、`sysinfo` 四行和 `berryctl ready` 必须互相吻合。探针 `PASS` 与产品 `READY` 是两个独立字段。只记录启动时的一次状态，不以回退后成功覆盖首错，不把后续画面回填为启动时状态。无需按虚拟机品牌增加形态或发行变体。

**取证与修复**：

- 原探针只读一份通用 release 内核，而 Watch 的 svcmgr 是编入内核的专用 flat。`just build-product-ready` 先构建通用内核，再将 Watch flat 与内核放在 `cargo-target/ready-watch`。实际启动前检查 ELF、特性标记及完整 flat 字节，非 Watch 内核反向拒收该标记。Watch 按产品使用 192 MiB 虚拟机内存，穿戴壳静态堆上限仍是 1 MiB。该配对是诊断输入，不增加发布附件。
- 首次 HVF 串口 `f938dc82dbc263f1…` 实见 `watch-shell: presented seq=34 split=0`、`DEGRADED input:crown`，回显却被两条 intent 诊断切成 `s` 与 `ysinfo`；四行实际身份正确。无头首轮 `e9aa851e375547b9…` 的 `berryctl ready` 也被完整 SCHED 行切开。不能由此断言以前未留档的所有错配同因。两条命令各在新提示符后一次写入（≤16 B）；只在逐字符匹配回显时允许已知、完整的 intent 或调度计数行插入，绝不清洗身份或判决。唯一 `.berryver` 常规文件、uname 版本快照、board/form 及逐字应答均需对齐。
- rich 原始串口 `9b6521c611c68e1b…`：`fa_ping` 即时 poll 返回 -11，随后 `fa_pong` 超时 -110。保留首次 poll，仅 -EAGAIN 可在原通道上有界等待一次，128 轮最多两次迟到；命中和直切仍需 ≥126，消息长度、无附件与 PONG 逐字检查。第二次 `86497471ec4a3844…` 通过 FAST 后暴露 `it_sinkA` 和 `it_mid` 假设 spawn 顺序等于发送顺序。CH1/2/3/5 各自在真实 READABLE 后接收并验 8 B 载荷；终态探针不计入尚在等消息或定时器的任务。未改变通用调度、系统调用、产品时钟、借入策略和超支判据。

**`a5571aeb1` 实测**：三产品 `--accel auto` 及单独 Watch `--accel tcg`。四次均只尝试一个后端；无头与 rich 内核 `cbd636fca5bc105e…`，Watch 内核 `a6b80e4258009141…`、flat `f5d9a51431ed09f3…`。下表摘要为 SHA-256 前 16 位；耗时见[宿主矩阵](../虚拟机镜像与验收矩阵.md)。

| 产品 | 后端 | 盘 | 串口 | 快照核对 | 客机状态 |
|---|---|---|---|---|---|
| headless | HVF | `e804f4ae8bc42b83` | `c1f6fb379b682edf` | PASS | `UNREADY PROBE_FAILED vnet` |
| Watch | HVF | `c0ba1e1c75f4c466` | `ae65e78df0bbc716` | PASS | `DEGRADED OPTIONAL_DEGRADED crown` |
| Watch | TCG | `c0ba1e1c75f4c466` | `a3fb3c009b497859` | PASS | 同盘、同 INITRD、所有状态字段一致 |
| rich | TCG 指令钟 | `2dd6f37bdacb66d0` | `ee6813dfb74924f3` | PASS | `UNREADY PROBE_FAILED screen` |

`SMOKE_PHASES=boot just smoke` 32/32；串口 `4163a3b6c11fc708…` 包含 `FAST-K ok`、`F FAST ok`（hits=128、direct=128、miss=1507、ckpt=1426，均为已有遥测计数口径）及 `I INTENT ok`。`smoke-product-ready.py --self-test` 拒 16 个通用回执、12 个 Watch、4 个内核、4 个版本和 1 个装配变异。原始生成物在复核并提取摘要后回收。

**附加性能对照（非跨机绝对值认证）**：`python3 -B tools/bench.py --icount` 用仓内历史表在本机报 9 项差异，未改历史文件、未放宽 L2。按 `tools/bench_baseline_icount.txt` 的同机口径，另取原样 `main@a3cdbed2a` 独立构建并运行；它与本批均对历史表返回 1，两棵树在同台 Darwin arm64、QEMU 11.2.0、rustc 1.97.0 的十项实测逐值一致。按工具输出顺序 `cntvct_pair/frame_alloc4k/frame_alloc64k/handle_evt/pick_scan/send_recv_pair/svc_roundtrip/switch_pair/vmo_commit1p/vmo_rw4k` 均为 `0/35/39/655/262/1190/47/1173/682/6957`。结论仅为相对本机未改主线无新增漂移，不报告历史绝对门通过。

```sh
export CARGO_TARGET_DIR="$PWD/cargo-target" RUSTC_WRAPPER= CARGO_BUILD_JOBS=4 PYTHONDONTWRITEBYTECODE=1
just build-product-ready
python3 -B tools/smoke-product-ready.py --self-test
python3 -B tools/smoke-product-ready.py --accel auto --output out/logs/ready-matrix
python3 -B tools/smoke-product-ready.py --product qemu-virt-watch --accel tcg --output out/logs/ready-watch-tcg
SMOKE_PHASES=boot just smoke
```
