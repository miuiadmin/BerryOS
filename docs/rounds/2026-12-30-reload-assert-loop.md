### 方向 6.7 热重载闭环断言命令（2026-12-30）

新增 `berry dev reload-assert <app> --assert <predicate>` 宿主单命令：候选 BUI
经现有 `tools/mkbui.py` 编译，沿既有 APP_RELOAD 调试通路经串口驱动
`berryctl reload`，语义 oracle 只消费既有回执，不新增 wire type、syscall、
生产 sentinel 或第二套语义编码。成功输出 `berry.reload-assert.v1` 机读回执，
谓词不匹配输出 FAIL 回执并以退出码 8 结束；旧树保留由既有 APP_RELOAD
原子事务负责，本命令从不发第二次 reload 去试探。

谓词分两族，按 oracle 分流且互不冒充：记录族（`focused`、`label=`、
`focused-label=`、`entries=`）只对 P0 记录评估——离线 `--frame`（裸 P0 或
8 字节 LE 帧前缀）、`--tree-log`（`launcher: SEMTREE` transcript）、`--tree`
（`berry.semantic-tree.v1`）；ACK 族（`status=`、`generation=`、`frame=`）只对
应用 ACK 元数据评估。误配显式报错：ACK 谓词打在 P0 记录上报「APP_RELOAD
ACK predicate」，记录谓词打在 ACK 上报「needs P0 records」，绝不静默通过。

`--run` 实时腿经现有 serial chardev 驱动 bsh，`wait_live` 只认新鲜回执
（`APP_RELOAD ACK … status=applied` 配 `dev-loop: semantic-stable`、
`SEMTREE end` 或 `berryctl: tree-query done`）。生产形来宾从不序列化重载后
的 P0 记录——现有 APP_RELOAD 通路只导出应用 ACK 与稳态元数据行，故 `--run`
在无 SEMTREE 块时回落到真实 ACK oracle，而非声称记录级观测。

#### 证据

- 宿主单测 `tools/berry` `reload_assert` 6 腿全绿：谓词解析与未知/畸形拒面、
  记录评估正负、SEMTREE transcript 取最新完整块且坏块不顶替、帧读取裸/前缀/
  截断拒、ACK 谓词与解析（最新 ACK 胜、稳态标记、非 applied 不计稳态）、
  ACK 评估正负与双 oracle 误配显式拒。`--self-test` 输出 PASS 回执。
- `cargo nextest run --manifest-path tools/berry/Cargo.toml --target aarch64-apple-darwin`：
  483 全绿（含新增 6 腿）。离线 `--tree` 正例 PASS；`label=Missing` 负例输出
  FAIL 回执、rc=8。
- 门禁实跑通过：`docs-audit --check`/`--self-test`、`selftest_guard`、
  `gui_guard --self-test`/`--edge`、`testhost_wiring_guard --check`（138 接线
  2 豁免）、`check-berry-naming` 自检 + 实扫（247 包 21 bin，stale=0）、
  `writable_globals --check`、`test-product-image-dispatch`、`libc_surface
  --check`（869）、`check-workspace-locks` 无参/`--offline`（95）、`gen_abi
  --check`（49 号）、`wire_ledger --check`（87 op 7 proto）、`just --dry-run
  test-host`、`git diff --check`。
- 真实 EFI 腿 `NOT_RUN(reason=guest kernel panicked before bsh: image
  packaged a stale prebuilt kernel ELF 0.2.1-beta.18-dirty from the shared
  ~/.cargo-target, owned by another worktree (berryos-selfheal5), failing
  "KVA alias check failed: TTBR1 high-half not translating"; rebuilding would
  clobber that shared artifact, so it was not rebuilt)`。ARM64
  `qemu-virt-rich` 镜像 `118,489,088 B` 已建成（sha256 `e1481bcf35ee…`），
  固件经 BerryBoot 装载内核与 initrd 均成功；串口 sha256、`generation=2`
  应用 ACK 与「负例无新 ACK、generation 不变」因此均未取得，不以离线模型
  冒充来宾证据。
  - 集成侧复核（批 #16）补记更深的缺口：即便内核来自本树，`--run` 需要一个带
    `serial.sock` 的 `berry run` 目录，而现有 `berry run` 只裸靴内核、不承载桌面
    产品盘与 APP_RELOAD 调试门——live 腿的真实缺口是「桌面产品会话的 run 目录
    生产者」（`berry run` 产品模式或 smoke-desktop-rt 串口 chardev 适配），
    留待下片；离线 oracle 腿、`--self-test` 与 host 单测已在批树复核。
  - 修正（方向 6.9，2026-12-31）：上述 `KVA alias check failed: TTBR1 high-half
    not translating` 在同一构建/派生镜像下于 **HVF** 复现、**TCG** 正常，归因为本机
    QEMU/HVF 既有问题而非陈旧内核；真实闭环（run 目录生产者 + 正负 EFI）见
    `2026-12-31-desktop-runmode.md`。

#### 边界

`x86_64-unknown-linux-gnu` 交叉检查 `NOT_RUN(reason=host lacks a Linux
sysroot; ring build fails on assert.h)`，与基线一致。真实设备、任意第三方
应用、Rust 原生代码替换、生产盘上的 reload 入口均 `NOT_PROVEN`；生产盘
无 debug gift、无 `etc/dev-loop-debug`，本命令只在显式 UserDebug 档生效。
