### 方向 5/6/7 同一调试会话的双候选重载（2026-12-31）

沿用 `rootfs-reemit` 与原 `APP_RELOAD` 请求、ACK、稳态通道。只在显式 `berry run --product qemu-virt-rich --reload-debug` 时允许提供一到两份 `--reload-source`，先编译并验证 BUI1，再按固定槽装入临时调试盘。不给参数保持原来的单样例。两份数据须不同；单份不超过既有 wire 上限。不接受任意来宾路径，不改生产盘、不增权、不传 ELF。

`reload-assert` 默认核 `/etc/APPDEMO.BUI`，第二份显式选 `--from /etc/APPNEXT.BUI`。每次发送前核对源、会话快照、唯一常规 CPIO 成员和绑定回执，然后带上已观察的期望代数。两个槽共用同一个 APPDEMO 会话；同一进程内 A→B 预期代/帧 1→2，幂等重放 B 保持 2，切回 A 是新请求，代/帧 3。缺席、错槽、未打包的第三份、重复候选和调试门关闭均须失败。这里只证明预置纯数据候选与回执，不代表运行时任意上传、生产热换或窗口已呈现。

`35b2d9ce3`：`just check` 通过。`berry run --product qemu-virt-rich --reload-debug --accel hvf --memory 512 --keep` 在两个重复的 `--reload-source` 选项分别传入 `a.bui.toml` 与 `b.bui.toml`，两份 BUI1 SHA-256 前缀为 `e13f5439c1ca843e`、`92081d171e5f7f56`。同一实例请求 1–4 的期望旧代分别为 0/1/2/2，实收代与帧均为 1/2/2/3。关闭调试门、超出两槽返回 2；重复候选、第三份与错槽返回 7。两次只读断言返回 0、8，仍只有 4 个 ACK，`serial.sha256` 不变。复验命令见 [工具说明](../../tools/README.md)。

首轮 `cargo nextest run --offline --locked --manifest-path tools/berry/Cargo.toml --target "$(rustc --print host-tuple)"` 499/499、0 跳过，摘要带一条 `leaky`（该轮仅保留失败项，未定位到具体测试）。在集成点 `ad1869200` 复跑，显式 `--status-level leak --final-status-level all`，默认并发与 `--test-threads 4` 各 499/499、0 跳过，均未再观察到该警告。记录为未复现而非已修复。
