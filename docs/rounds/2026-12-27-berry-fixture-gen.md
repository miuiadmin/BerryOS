### 方向 5.7 确定性测试数据工厂与相册消费实证（2026-12-27）

`berry fixture gen` 以独立种子流生成 contacts、sms、photos、notes、tree，清单 `berry.fixture.v1` 逐文件记录 kind、属主、路径、条数、SHA-256、fs 与私树准入；`tree` 复用 `semantic-fixture` 编码检查。`test-host` 接入 `tools/test-fixture-gen.py --self-test`。宿主目录不是设备，清单不授能、不充当回执。`$appdata` 的逻辑 `DATA/<APP_ID>` 对应 FAT 的 `SBX/<APP_ID>`，向 CPIO 追加同名文件不会填充私树。五类当前私树准入均为 `refused`。

`just image` 后运行 `python3 -B tools/smoke-fixture-gen.py --output out/logs/fixture-gen`。一次性完整 GUI 卷只追加 seed 7 的 `PHOTOS.JSN`，同一 ARM64 EFI/pflash 镜像、独立变量盘和带 `GUI8.SMK` 的公共 FAT12 盘，保留 ktest、关闭演示字符流。对拍包内 `PHOTOS` 的 `rootfs` 声明后，只改变公共 FAT 根的相册状态。GUI8 两格布局实收 12 个节点（首轮直接用 30–40 节点门失败；现按本投影精确核对 12 条、同帧 Gallery 及 `berry semantic-tree`，原 GUI8 门未动）。QMP 点击 Photos 节点 165，两靴均实收 `eco: app PHOTOS it 03` 与 `photos: vector font ok`。种子 7 / 8 期望样张索引 `[0,4]` / `[1]`，稳定截图实测网格 2 / 1，色板 `[0,1]` / `[1]`，RGB SHA-256 前缀 `f35734b1e194` / `8943cb8958dd`。证据只覆盖既有样张的公共盘状态，不是应用内 SEMTREE 或私树消费。

`tools/berry` nextest 468/468；五类 CLI 自测、GUI8 自测、原盘 `gui8-smoke.py --only-a` 和 `smoke-test-plan.py` 的 APPDEMO 语义点击、预期首败及离线复验通过。无 guest、svcmgr 或产品改动。CONTACTS/MMS 无 fs 授权且只读内置种子，`consumption=NOT_PROVEN`；NOTES 无现役应用，tree 是离线夹具；真机 `NOT_PROVEN`。后续开片「应用 fs 授权与私树数据面」。
