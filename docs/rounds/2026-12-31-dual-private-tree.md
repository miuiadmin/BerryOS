### 方向 9/10 双应用私树同名隔离（2026-12-31）

在 `fsmgr` FAT host 夹具中补齐 CONTACTS/MMS 双私根回归。两个 `SBX/<APP_ID>` 根各有一份内容不同的 `NOTE.TXT`，另分别有 `PHONE.TXT`、`SMS.TXT`，这样即使子项数相同也能识别根串换。重挂卷后建立同名 RAM 覆盖，分次移除两个 `DATA/<APP_ID>` 根。每一步核对服务分派的 `LIST`、`READDIR`、`STAT` 以及 FAT 文件内容。另验跨域写策略返回值与同一棵树公共根的可见项，不把直接 FAT 读取当作客机句柄隔离证据。

实现只扩展 `user/bins/fsmgr/host/fat-host/tests/fat_host.rs` 的参数化根视图断言与双应用用例；未改 ABI、策略、鉴权路径、生产入口或其他工作树。验证命令：`cargo test --offline --locked --manifest-path user/bins/fsmgr/host/Cargo.toml --target "$(rustc --print host-tuple)" --test fat_host`，84/84 通过。
