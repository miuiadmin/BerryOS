### 方向 10 私树根视图回落一致性（2026-12-31）

设计：私有 RAM 根只是覆盖层，FAT `SBX/<APP_ID>` 才是持久事实源；实现：私根的 RAM 目录缺席时按空覆盖层继续列举同一卷目录，避免 LIST/READDIR/STAT 与 GET 分叉。门：fsmgr FAT host 正例验证删掉 RAM 根后仍可见私有卷文件，反例验证公面仍看不到 `SBX` 及其文件。边界：仅 host 路径分派与现有 FAT 夹具，不动 kernel、ABI、策略阈值、签名资产或真实靴证据。

集成复核：`dir_items` 的空结果还可能是同名文件，须再核 `stat`，仅缺席时允许回落。同名文件对三种根查询均回 `ST_BAD`；直接迭代借用的 RAM 子项，不再另建目录向量。`cargo test --offline --locked --manifest-path user/bins/fsmgr/host/Cargo.toml --target "$(rustc --print host-tuple)" --test fat_host` 83/83。
