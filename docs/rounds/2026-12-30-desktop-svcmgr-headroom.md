### 方向 4.12 桌面形 svcmgr 预算余量回收（2026-12-30）

本片镜像 2.11 的方法，审计桌面形 svcmgr（`desktop`/`phone`/`tablet`/`server-headless`/`cli` 共用的默认 feature 构建）仍编译的 watch-only / light-shell / server-only 代码与静态表，并在既有 `watch-semantic-consumer` feature 下 cfg 裁剪。唯一源改动：`user/bins/svcmgr/src/main.rs` 中 `run_rootfs_child` 的 `light_shell` 绑定。

#### 审计结论

基线（同树 `origin/main 76d0044f8`，同机复现）：desktop `rw_end=210896`、`bss_headroom=2096B`、`data_end=187904`；watch `rw_end=194520`、`bss_headroom=18472B`、`data_end=172128`——与 4.11/2.11 轮次记录逐字相同。段尺寸：desktop `.text 0x20e94 / .rodata 0x9408 / .data 0x2b50 / .bss 0x59d0`；watch `.text 0x1d5a8 / .rodata 0x8f58 / .data 0x2b50 / .bss 0x5778`。

用不 strip 的审计 ELF（分离 target dir、`llvm-nm --demangle` 对拍）做 desktop↔watch 符号差：

- `.bss` 按对象差：desktop 独有仅 `APP_SLOTS_TBL`（560B）与 `APP_ACCOUNT_N`/`IT_WAIT_*`/`RUNTIME_DEBUG_CLIENT`（合计 37B），全部是桌面 app 批/回读门/UserDebug 的必需面；**watch 独有 `.bss` 对象为零**——`.bss` 面没有可回收的 watch 表。
- `.text` 差：desktop 独有约 20.5KiB（`berry_manifest::parse` 7500B、`app_launch` 3860B、`app_read_guards`、`bap_scan`、`p3_sig_guard` 等）是 watch 因 `apps = &mut []` 被 LTO 整体消除的**桌面 appd 基座**，桌面/手机/平板必需，不是 watch-only；watch 独有 `.text` 仅 `spawn_watch_probed`（136B，已 feature 门）与 `WATCH_SEMANTIC_CONSUMER_MARKER`（24B rodata，已门）。
- 全量枚举桌面构建里 `svcmgr::*`/`tree_probe::*`/`warm_restart::*`/`fontgift::*` 函数后，**唯一未受 feature 门、语义上 watch-only 的路径是 light-shell**：`light_shell = configured.then(|| cpio_find(H_ROOTFS, b"bin/berry-watch-shell")).flatten()` 及其 `if let Some(..) = light_shell` spawn 分支（桌面分支经 `spawn_probed` 拉 `bin/berry-watch-shell`）。`bin/berry-watch-shell` 不在 `tools/rootfs-manifest.toml`，只有 `tools/rootfs_variant.py` 的 `watch` 变体 `derive()` 添加它，`tools/test-product-contract.py:206` 钉死其缺席于所有非 watch 产品——因此 desktop/phone/tablet 上 `light_shell` 恒为 `None`，该分支结构性死码。
- 依赖 crate（`berry-svcctl`/`berry-manifest`/`berry-appproto`/`berry-guiproto`/`berry-pkgtx`/`berry-exec`/`berry-crypto` 等）均无 `[features]`；`watch-semantic-consumer` 是唯一产品级 cfg 杠杆，新增 feature 会改 crate 元数据哈希、破坏 watch 字节同一，故不新增。

#### 改动

```rust
#[cfg(feature = "watch-semantic-consumer")]
let light_shell = configured.then(|| cpio_find(H_ROOTFS, b"bin/berry-watch-shell")).flatten();
#[cfg(not(feature = "watch-semantic-consumer"))]
let light_shell: Option<(u64, u64)> = None;
```

watch 构建看到逐字相同的绑定；desktop 构建的 `light_shell` 为常量 `None`，`if let` 分支在 MIR 层折叠，`bin/berry-watch-shell` / `watch-shell spawn` 两串随之离开 rodata。`#[cfg(not(..))]` 的 `shell_gifts`/`shell_args`/`spawn_probed(..)` 子臂保留在 AST 里但不可达。

#### 预算（正式配方，同树两次）

`RUSTC_WRAPPER= CARGO_TARGET_DIR=cargo-target just build-user` fresh 重量：

| 形 | 改前 | 改后 | Δ |
| --- | --- | --- | --- |
| desktop `bss_headroom` | `2096B` | **`2528B`** | `+432B` |
| desktop `rw_end` / `data_end` | `210896` / `187904` | `210464` / `187472` | `−432B` |
| watch `bss_headroom` | `18472B` | `18472B` | `0` |

两形 `flat_size=flat_max=212992`、`margin=2048`，正式 ARM64 budget gate 通过。nm 对账（审计 ELF）：`run_rootfs_child` 17448→17036（`−412B`）、`run_rootfs_child::{closure#2}`（60B）移除，`.text+.rodata` 符号总量 134904→134504；desktop 审计 ELF 中 `berry-watch-shell`/`watch-shell spawn` 串残留 `0`。

**>=4096B 目标：NOT_PROVEN（cfg 法）。** 回收后 `2528B`，距 4096B 差 1568B。原因即上文审计：桌面构建里不再存在 watch-only / server-only / light-shell / tablet-only 的代码或静态表——tablet 与桌面共用同一 svcmgr 二进制，server-headless/cli 是同一二进制的 rootfs 子集（`fb absent`/`gui off` 路径在桌面 ktest 形同样到达），`tree_probe`（生产形 TREE_QUERY 经启动器 stdin 槽）与 `warm_restart` 是桌面/手机/平板功能。剩余 desktop↔watch 差量全部是桌面必需的 appd 基座。对冲到 4096B 须走 4.11 轮次建议的去重路线（forced 路径/`APP_CHILDREN` 名表/probe 常量复用），那会触及两形共享代码、破坏 watch 字节同一，不在本片方法与硬线内。

#### 字节同一

- **watch 同树对拍**：`just build-user-watch` 产物与改前基线 `cmp` 逐字节相同——ELF sha256 `294c7b70463f…`、flat sha256 `2d568f7b5a92…`（两次独立构建均相同）。
- **desktop 同树两次** `just build-user`：ELF `1d7346306a4f…`、flat `c02f36b4f348…` 逐字节相同。
- 内核嵌入核对：`tools/paths.sh kernel`（sha256 `984e639bae4f…`）含新 desktop flat `c02f36b4…`、不含 watch flat。

#### host 与 EFI 证据

- svcmgr host 单测：desktop `103 passed`；watch-feature `102 passed`（与 4.11 基线计数相同）。
- `smoke-desktop-selfheal.py --self-test`：PASS，`59` mutations rejected；steady boundary `15` mutations；rollback `38 source + 64 receipt` mutations；online `3`；residue `10`；BUI load-swap 单源合同通过；`test-desktop-boundary.py` OK；form-projection / product-contract selftest 通过。
- **EFI/pflash 实靴（TCG，串行独占，每腿前等 1 分钟 load < 10）**：
  - selfheal 单 child 腿 `--child gui-wmd`（腿前 load 8.99）：`runtime_receipt=PASS`，实收 `berry.desktop-selfheal.v1 child=wmd detected=1 reaped=1 rolled_back=1 restarted=1 tree_ready=NOT_PROVEN`，`stop_generations=[1]`、`restart_generations=[2]`、`stop_mask=0x00`；kernel sha256 `984e639bae4f…`、serial sha256 `670ba42d0fa6…`。
  - selfheal 耗尽腿 `--exhaustion-only`（腿前 load 9.51）：`runtime_receipt=PASS`，`stop_generations=[1,3,7,9]`、`restart_generations=[2,4,8]`、`stop_mask=0x00`，四条 wire receipts `restarted=1,1,1,0`；恰一条 `READY_DIAG state=UNREADY product=unknown board=unknown reason=DESKTOP_SELFHEAL target=desktop cap=display:primary policy=required detail=retry-exhausted …`（4.11 回退形态，逐字相同）；kernel sha256 `984e639bae4f…`、serial sha256 `52aedf7e4c35…`。两腿串口各含两条 `=== EXCEPTION` 行，均为靴期 ktest 夹具（`[exc] inject brk #0x42` 与 EL0 用户态 D-abort 自检，两腿同行号、先于 `eco: steady: armed`），非 svcmgr 崩溃；`KERNEL PANIC` 为零，稳态序列 `armed → status mask=0x0f → steady: done` 完整。
  - 两腿证明新桌面 svcmgr 的完整四链监督、4.3 账本回滚、重启路径与 4.11 的 UNREADY 裁决在客机上行为不变。

#### 边界

- 4.11 的 `UNREADY` 裁决、`DESKTOP_SELFHEAL` 回退串与 `selfheal_unready` 字段零触碰；其 host 断言与 59 变异自检全绿。
- phone/tablet 与 desktop 共用同一 svcmgr 二进制，行为由 host 单测 + 上述两条 EFI 腿背书；phone/tablet 产品各自实靴、普通 steady 腿与 `server-headless`/`cli` 实靴 `NOT_RUN`（本片未构建其镜像）。
- 真实硬件、VMware/VirtualBox、功耗/唤醒：`NOT_PROVEN`。
