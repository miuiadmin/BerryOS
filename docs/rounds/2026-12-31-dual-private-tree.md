### 方向 9/10 双应用私树同名隔离（2026-12-31）

在现有 `fsmgr` FAT host 夹具中补齐 CONTACTS/MMS 两个真实私有持久根的端到端回归：两棵 `SBX/<APP_ID>` 物理根各写入同名 `NOTE.TXT`，分别建立同名 RAM 覆盖文件并核对根 `LIST`、`READDIR`、`STAT` 的去重结果；移除覆盖文件与 `DATA/<APP_ID>` 根后，两个私根仍各自回落到自己的 FAT 文件，内容互不串读。回归同时核对 owner-domain 跨应用写拒绝与同属主放行，以及公共根仍可见自身 `DATA`、不列 `SBX` 或私有同名项。

实现只扩展 `user/bins/fsmgr/host/fat-host/tests/fat_host.rs` 的参数化根视图断言与双应用用例；未改 ABI、策略、鉴权路径、生产入口或其他工作树。验证命令：`cargo test --offline --locked --manifest-path user/bins/fsmgr/host/Cargo.toml --target "$(rustc --print host-tuple)" --test fat_host`，84/84 通过。
