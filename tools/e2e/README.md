# BerryOS 四轨黑盒自动化测试体系 (`tools/e2e/`)

本目录实现 BerryOS 真正的黑盒 E2E、软件包全生命周期、宏观性能/泄漏回归、以及正交兼容性矩阵测试。所有测试统一遵循三条红线：

1. **只测最终出货产物**：默认启动生产整盘镜像（`noktest=1`、`demo-face=off`、只读 snapshot 系统盘 + 独立持久化 FAT 数据盘）。
2. **失败即取证**：任何失败自动落盘证据包（`serial.log`、`qemu.log`、`cmd.txt`、PNG 关键帧、`report.json`、一键复现脚本 `repro.sh`）。
3. **测试分层、环境分离**：
   - **L1 PR 门禁（`.github/workflows/public-ci.yml` + `host-tests.yml`）**：全量编译（含 `check-guest-apps.sh` + `check-bap-all.py`）+ 快单测 + 全部 6 份零 QEMU 框架自检（`just e2e-selftest`）。
   - **L2 每日构建 / 发版预检（`.github/workflows/e2e-nightly.yml`）**：在固定硬件自托管 runner（HVF/KVM）或托管 runner 上跑完整四轨（`e2e-prod` / `e2e-pkg` / `perf-e2e` / `soak-e2e` / `e2e-compat`）。
   - **L3 发版前门禁**：对最终 Release `.img` 执行完整四轨 + 30 分钟长稳；无自动化硬件机架的真机（如 R11s）如实标记 `MANUAL_REQUIRED`，不造假绿。

---

## 四条测试轨与常用命令

| 轨道 | 模块 | 命令 | 专抓哪类 bug |
| :--- | :--- | :--- | :--- |
| **自检** | 全部 7 模块 | `just e2e-selftest` | 测试框架自身回归（零 QEMU，< 2s） |
| **一键总控** | `run_all.py` | `just e2e-all --profile quick\|full\|release` | 单命令串跑全四轨并生成 `SUMMARY.md` 总成绩单 |
| **Track 1 · 生产黑盒 E2E** | `runner.py` / `journeys.py` / `sentinel.py` | `just e2e-prod --journeys J1..J11` | 开机/持久化（J1）、全应用/字体（J2）、多任务（J3）、深色/导航（J4）、`SIGKILL` 断电（J5）、8×TCP+RST（J6）、坏盘+多簇 SHA256（J7）、160M/192M 低内存（J8）、跨重启深色+FAT 回收+沙箱 `EACCES`（J9）、16× 进程零泄漏+DNS `NXDOMAIN`+FAT 边界（J10）、**EFI 真多核 SMP（2/4 核）+ `Ctrl-C` SIGINT + 满盘 `ENOSPC` 恢复（J11）** |
| **Track 2 · 软件包 `.bap`** | `check-bap-all.py` / `pkg_corpus.py` / `suite_pkg.py` | `just check-bap-all` / `just e2e-pkg` | `.bap` 打包违规、`rootfs.cpio` 漂移、第三方 SDK 编不过、坏包拖死 `svcmgr`、越权/篡改签名、旧版本 `.bap` ABI 破坏 |
| **Track 3 · 宏观性能与长稳** | `perf_metrics.py` / `suite_perf.py` / `suite_soak.py` | `just perf-e2e` / `just soak-e2e` | 冷启变慢、应用首帧卡顿、丢帧、稳态内核 `free`/`ps` 慢内存与任务泄漏、256M 多核竞态/OOM/死锁 |
| **Track 4 · 正交兼容矩阵** | `matrix_compat.py` | `just e2e-compat` | SMP 并发、横屏/4:3 分辨率错位、`ramfb` 显卡回退、POSIX/shell 文件系统语义、HVF/KVM、无头 CLI 与 x86 OVMF |

---

## 典型用法示例

```bash
# 1. PR 级快速自检与软件包门禁
just e2e-selftest
bash tools/check-guest-apps.sh
just check-bap-all

# 2. 跑生产镜像黑盒用户旅程（J1 持久化 / J2 全量应用 / J3 多任务快打）
just e2e-prod --journeys J1,J2,J3 --accel tcg

# 3. 冻结发版 .bap 快照供未来向后兼容回归，并跑完整软件包 E2E（P1~P5）
just e2e-pkg --freeze user/userbins/app/BROWSER.bap --label v0.2.1
just e2e-pkg --suites P1,P2,P3,P4,P5

# 4. 宏观性能采样与泄漏斜率回归（固定硬件 HVF/KVM 加 --enforce-timing）
just perf-e2e --accel tcg --churn-rounds 10 --record-history
just soak-e2e --accel tcg --mem 256M --smp 2 --duration 900 --seed 2027

# 5. 正交兼容性矩阵（C1..C9）
just e2e-compat --cells C1,C2,C3,C4,C5,C6,C8,C9
```

---

## 事故驱动回归纪律（Bug-Driven Regression）

今后每次人肉发现一个漏网 bug（尤其是性能劣化、兼容崩溃、软件包异常），修复提交必须同步在 `tools/e2e/` 补入一条复现它的黑盒用例：**先看它稳定报红，再看修复后转绿**。不再新增“合成日志/纯串口打标”冒充 E2E。
