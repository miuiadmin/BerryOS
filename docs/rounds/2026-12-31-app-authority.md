### 方向 9/10 沙箱 fork 无效代数回收（2026-12-31）

修复 `user/bins/svcmgr/src/fs_gifts.rs` 的 `$appdata` 授权分派：fsmgr fork 返回非零客户端句柄但零代数时，原逻辑只过滤返回值而未关闭该句柄，连续拒绝会泄漏句柄槽；现在把无效返回中的非零句柄纳入统一回收，零句柄/无回执仍只回收已创建的零页 VMO，合法 `(endpoint, fork_txid)` 原样交付且不误关。宿主挂具覆盖 `(非零,0)`、`(0,非零)`、`(0,0)`、正常授权与既有失败路径；未去除 DUP、未扩权，未改 `svcmgr/src/main.rs`、kernel、bsh 或共享 ABI。

验证：`CARGO_NET_OFFLINE=true CARGO_BUILD_JOBS=2 cargo nextest run --manifest-path user/bins/svcmgr/Cargo.toml --lib --target aarch64-apple-darwin fs_gifts`（7/7 通过）。边界：该轮证明纯授权装配与句柄回收合同，未宣称 ARM64 EFI/客机运行期证据。
