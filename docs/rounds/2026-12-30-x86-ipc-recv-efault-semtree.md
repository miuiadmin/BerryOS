### 方向 12.9i x86 IPC receive/wait EFAULT 修复与 signed SEMTREE 真靴闭环（2026-12-30）

> 现行口径：以[统一标准](../x86桌面运行链与可插拔桌面-v1.0.md)为准；本轮仅保留历史证据，旧计划/缺口不再作为现状引用。

基线 `92c1ab94a`（12.9g 诊断片），收尾 rebase 到 `a7033bc82`（beta.19）。本片接回 12.9g park 分支 `park/x86-semtree-wiring` 的六刀实现（`a092496dc c2676ecaf b33268487 07a914a45 29ff80e4d 78c4780cc` 逐件 cherry-pick，`bsh_supervisor.rs`/`frameloop.rs`/svcmgr x86 `main.rs` 三处冲突手工合入，12.9g 崩溃/回滚代码保留），修掉阻断 EFAULT 的内核根因，让 x86 生产形桌面在 OVMF/q35/TCG 真靴上走完 signed TREE_QUERY 三轮读出、错签名 TextEdit 拒绝与 P0 回读。没有新 syscall、wire op 或 tag（`gen_abi --check`、`wire_ledger --check` 零改动）；`berry-sys`、`berry-libc` 零改动。

#### 根因链与内核修复（host 实证）

- **EFAULT 根因**：`bsh_supervisor::dispatch` 对普通 child 的 `CHANNEL_RECV` 以 `spec.stack` 作 base，而 park 客户端把 256B 收件缓冲放在 `.bss`（`0x3006350`），`Session::copy_message` 的窗口预检在拷贝前即拒 → `EFAULT`。新增 `Session::copy_message_window(args, payload, handles, base, end, leaf, window)`：逐字段 `writable`（逐页、window、user/present/RW）覆盖整段 `[base,end)`，再复用原 `copy_message`；bootstrap 路径仍 stack-only。Lead 硬线「PTE 预检逐页覆盖整段」由 `bsh_channel.rs` host 测试钉死：`.bss` 正例、跨 window 末端、中段洞、只读页、stack overlap 仍 `INVALID`、unmapped —— 12/12 PASS。
- **WAIT_ONE 契约**：`IPC_WAIT_ONE`（bsh_start `ipc_checked`）把 observed 写进 `req.buf`（那是 signals 入参），改 `wait_observed_ptr(req.buf, req.out)` → `req.out`，host 测试钉死。
- **VMO alias 归属**：`Links::receive` 只对 channel/alias 名转移 owner；对 `0x11000..` VMO 段保留 send 路径打的 `IN_FLIGHT`。supervisor 在拷贝成功后把 alias 归到接收任务，launcher 才能 `IPC_VMO_WRITE` 回写页。
- **OBJECT_WAIT 可命名 init 私有回环输出通道**（`loopback_signals`，`bsh_links.rs`）：仅 init（`owner == init+1`）、仅活槽且槽主为 init 才返回 `readable = pending`/`writable = !pending`；非 init 任务、外来句柄、死槽一律 `-9` 且不碰 observed 槽。host 负例：child 命名回环 / init 命名 child 槽 / 死槽（`bsh_links` 5/5 PASS）。动机：svcmgr 的 boot probe 与 DETACH 需要在所有输出端上停泊而不是忙轮询。
- **HLT 条件**：由「init 等待」改为「init 等待且全队列停泊（Running/OutputClosed 皆 `wait.is_some()`）」。动机：等待中的 init 会把仍在渲染的 launcher/guifbd 压到 PIT 100Hz（实测 6s 内到不了 `LAUNCH ok`）；边界：全停泊时仍 HLT 让 PS/2 到达，语义与原意一致。
- **过期期限让出一回合**：`OBJECT_WAIT` 命中失败且 `deadline <= now` 时不再立刻 `-110`，而是停泊一回合，重投帧（`Task::redeliver`）才报 `TIMEDOUT`。动机：TCG 下 launcher 的 vsync 期限恒已过期，原逻辑让 pump 以每回合一个 syscall 自旋，实测 524288 回合预算在 10s 内烧穿。
- **EOF 后恰一 syscall**：原 supervisor 在 stdout EOF（`OutputClosed`）即冻结任务，libc `exit` 的 `send_stdout_eof` → `PROCESS_EXIT` 第二步永远到不了，init 只能 TERMINATE 收 `-9`、丢退出码。现在 `OutputClosed` 任务再获一回合：`PROCESS_EXIT` 正常收码，其它 syscall 置 `Parked`（`libc::park` 的 clock 环不再逐回合自旋）。
- **回合预算** 4096 → 524288：signed 导出需五幅呈现帧，TCG 下 launcher 的过期 vsync 等待让队列持续 runnable；boot probe 本身以 guest 时限（12s）封顶，回合上限只是最后的 loud 兜底。

#### park 客户端缺陷逐条修正

1. Small 回复状态硬编码 6，`gp::ST_FULL` 实为 5 → 改 `ST_FULL = 5`。
2. `recv_query` 以 `rc as usize` 当长度（stdio 合同 rc 恒 0）→ 长度取 `*nbytes`，`rc >= 0` 改 `rc == 0`。
3. `small_marker` 把 11B 尾串 ` unchanged\n` 写进 10B 槽 → `copy_from_slice` panic（exit 70）→ 按尾串长度写。
4. 每个失败点独立退出码 11..28（ch/sig 缺、vmo create/write/read、dup、send/recv、parse、snapshot、search_node、TE 各步、readback 变化），真靴可按码定位。

**子 crate 化**：`berryctl-x86` 从共享 `user/bins/berryctl` 迁到 `user/bins/berryctl/x86/{Cargo.toml,Cargo.lock,src/main.rs}`（包名 `berry-berryctl-x86`，svcmgr/x86 同款独立工作区），`user/bins/berryctl/Cargo.toml` 与 `src/main.rs` 恢复基线字节；launcher 的 x86 分支（`2s<pubkey>` 授权派生 `default_tree_mode`、请求块 `berry_vmo_write`）全部进 `#[cfg(all(target_arch = "x86_64", target_env = "musl"))]` 块，非 x86 的 `let mode`、`berry_vmo_get_size`、`berry_vmo_write` 调用点与回复 send 原文不动。ARM64 `just build-user` 全部产物在同树 `92c1ab94a` ↔ 本片对拍逐字节恒等（见末尾）。

#### svcmgr x86：停泊与一条结构性约束

- boot probe 以 guest 时限（`PROBE_CAP_NS = 12s`）封顶，每轮排空后 `OBJECT_WAIT_MANY` 停泊在全部输出端；launcher 或导出器 EOF 即破。
- **结构性约束（x86 supervisor）**：child 的 stdout 是单槽私有输出通道，槽满时 supervisor「输出满则跳过该任务」直到 init 排空。因此任何对 child 停泊等待的路径都必须同时排空全部活 child 的输出，否则一行诊断就能把被等的服务冻结在 `poll` 之前。实测：launcher 被杀后 guifbd 打 `PANELARB stop`、gui-wmd 打 `send 对端终局 … -37`，两槽同时 pending；DETACH 只停泊在控制端时 wmd 3s 内零进展（per-task 计数定位），改停泊 `[ctl, 全部活输出]` 并醒后排空后立即得到 `WMDEAD ok detach`。
- 单槽还意味着 EOF 无法排在一行待决输出之后：probe/DETACH 用 `drain()` 把每个 child 排空到槽空再停泊，让 `poll` 的退出检查在同一轮看到被 TERMINATE 的 child（crash 腿的 `TERMINATED`/`closed=1` 由此恢复）。
- `WM DETACH` 以时限（`DETACH_CAP_NS = 3s`）取代固定 64 次轮询；子进程 EOF 后 reap 前 200ms 停泊宽限（`EXIT_GRACE_NS`，libc 先关 stdout 再 `PROCESS_EXIT`），`stop()` 标记 eof 让已关闭的输出通道离开后续等待集。

#### OVMF 实证（x86-desktop 产品盘，OVMF/q35/TCG，`tools/smoke-x86-desktop.py`）

生产正例两靴与 negdebug/crash 腿在 rebase 前（92c1ab94a 系）树上实跑；rebase 到 a7033bc82 并把 launcher 改为行数不变 seam 后，再跑一靴生产正例 + `--verify`（内核 sha `d06bea52…`、`semtree=PASS`、四键 PASS）作为最终树回执。

- **生产盘正例（三靴同形：rebase 前两靴 + 最终树一靴）**：`X86 bootstrap berryctl gifts=6` → `svcmgr: spawn berryctl tree-query` → `LAUNCH ok` → `eco: tq seq=1 tree=1 frame=2 entries=18` → `eco: tq seq=2 small required=936 unchanged`（103B 容量被拒、页全 0xa5 未写）→ `eco: tq seq=3 tree=2 frame=4 entries=18` → 64B 零签名 TextEdit 被拒：`launcher: tte mode=2 node=214 SignatureRequired` / `eco: tte node=214 status=signature-required` → 复查 `eco: tq seq=5 tree=3 frame=5 entries=18` + `eco: tte input=214 p0=unchanged bytes=0->0` → `berryctl: tree-query done rounds=5 probe=103 sig=refused` → `svcmgr: reap berryctl code=0` → `WMDEAD ok detach` / `svcmgr: WM shell detached` → wmd/inputd/guifbd 逆序 `reap code=-9` → `preload rolled back` → `X86 init grants revoked` → bsh `VMO ok`×2 / `IPC ok`×1 与 PS/2 随机回显。回执：`semtree=true`（`tree_export ∧ signature_refused ∧ reap 0`，链内顺序/tree 序号/`required == 18×52`/`entries` 恒 18 钉死）、`tier_wm=PASS`、`frame_present=PASS`、`client_frame=PASS`、`bounded_teardown=PASS`；`input_bridge=NOT_PROVEN`（本靴无 PS/2 `DEV_KEYBOARD` 应答）、整桌面 `status=NOT_PROVEN`（稳态边界与主线同形）。`--verify` 离线复核 rc=0。
- **负例 `--negative-debug`（生产盘）**：`debug_gate_negative=PASS`，`crash_trigger`/`terminated`/`lease_revoked` 皆 false，仅 6.8 selector 原有四条 `DEBUG gate/target/stop/exited` 行；`supervisor_rollback=NOT_RUN(reason=production-form negative: trigger inert by design)`；`semtree=true`、`bounded_teardown=PASS` 不受影响。
- **crash 腿 `--crash-debug`（`X86_CRASH_ROLLBACK_DEBUG=1` 盘，`ROOTFS.CPI 4,145,152 B`，内核字节不变）**：`svcmgr: crash trigger armed child=berry-launcher` → `X86 launcher leases revoked gifts[5]=0 gifts[6]=0 backing=retained` → `svcmgr: TERMINATED berry-launcher` → `preload unready closed=1` → 逆序 reap → `preload rolled back`，`supervisor_rollback=PASS`，`input_bridge=PASS`（该靴 PS/2 应答），`bounded_teardown=NOT_PROVEN`（crash 腿不冒充 live teardown，与 12.9g 同形）。
- smoke self-test 覆盖：第六 bootstrap 缺失、berryctl gifts≠6、reap 顺序（exporter 先于 undo）、tree 序号错、缺 small、done 早于 seq3、reap 非 0、TE 未拒、readback 变化、`required` 不等于 936。

#### 尺寸与门禁

- 生产内核 ELF `2,093,824 B`（`.text 0x155c4`、`.usrprog 0x908`、`.rodata 0xbefb4`、`.data 0x3920`、`.bss 0x125010`；2 MiB EFI 暂存帽 `2,097,152 B`，余 `3,328 B`；a7033bc82 基线上 sha256 `d06bea52099a…`）；`ROOTFS.CPI 4,136,960 B`（帽 `4,194,304 B`；实靴回执盘 sha256 `05c4a84371ca…`；最终树仅再去掉 `tools/fixtures/tree-query/sig.hex` 末尾一个空行——该文件经 `include_str!`+`trim()` 消费，ROOTFS 只差 svcmgr 内嵌串这一个字节，重建未靴盘 sha256 `e1a0ea8d92de…`，内核字节同 `d06bea52…`；按 lead 指示未再开靴）；`berry-berryctl-x86` 11,768 B；crash 夹具盘 `ROOTFS.CPI 4,145,152 B`、内核字节不变。
- **ARM64 字节恒等（同树对拍，`just build-user` 于 a7033bc82 ↔ 本片，`rootfs*.cpio` 因内嵌 `.berryver` git sha 排除）**：61/61 产物 sha256 全等（`kernel/src/userbins/*.bin`、`user/userbins/*.bap`、aarch64-unknown-none/linux-musl 全部 ELF，含 `berry-launcher 654a096c9d52…`、`berryctl`、`svcmgr`、`gui-wmd`、`guifbd`）。launcher 的做法：共享 `frameloop.rs` 原有每一行都留在原位，三处表达式按行数不变换成内联助手（`tree_mode()`/`page_size_ok()`/`write_page()`），x86 专有体全部追加在文件末尾——任何在 panic 点上方插行都会改写 `.data.rel.ro` 里 84 字节的 `Location` 行号（首版对拍即如此差异），这是共享源上「字节恒等」的结构性前提。
- host 门禁全 PASS：`bsh_channel` 12/12、`bsh_links` 5/5、berry-launcher lib 4/4、`smoke-x86-desktop --self-test/--verify`、docs-audit、selftest_guard、gui_guard、testhost_wiring_guard、naming/public-names、writable_globals、product-image-dispatch、shvarcheck、libc_surface、gen_abi、wire_ledger、x86 static gate、`just --dry-run test-host`、`check-svcmgr-budget`（ARM64 svcmgr 不变：`bss_headroom 2752`、`flat_size 212992`）。
- CI x86_64 job 的 mini shell/headless 腿：`smoke-x86-mini --storage` 靴到 `X86 EFI mini shell exited` 后 smoke 挂起无回执（NOT_PROVEN），`--large` 与 `image-product x86-headless` 腿按 lead 指示终止不再开新靴（NOT_RUN）；HLT/等待语义变化对 bsh 路径无影响（supervisor 只在 svcmgr 为 init 的桌面队列启用），但该两腿留待 CI 复核。

#### 边界

- 生产盘 `BERRY_TREE_QUERY` 不含 `t` 标志，GUI8 `SEMTREE … end n= p=` dump 仍不可达；本片证据是 signed TREE_QUERY 会话本身，不冒充 dump。
- `input_bridge` 在多数靴仍 NOT_PROVEN（无 PS/2 `DEV_KEYBOARD` 应答，TCG 时序）；VMware、VirtualBox、真机与长期稳态仍 NOT_RUN。
- x86 `Links` 对死对端不置 READABLE、`receive` 对空死端仍 `-11`（ARM64 为 PEER_CLOSED 唤醒 + DEAD），launcher 死于会话中时 gui-wmd 以自身 `send 对端终局`/`帽到点丢帧` 路径降级；本片不改该语义。
