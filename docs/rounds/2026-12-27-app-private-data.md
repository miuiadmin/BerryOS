### 方向 5.8 应用 fs 授权与私树数据面（2026-12-27）

CONTACTS 与 MMS 的真实 GUI 应用 manifest 申请 `fs = ["$appdata"]`，通过 `berry_sdk::storage::Storage` 读取相对路径 `CONTACTS.JSN` / `MMS.JSN`，消费 `berry.fixture.v1` 的 `schema=1,records`；坏读或缺席回退内置种子，收藏和消息提交经 SDK 原子写回。appstub fallback manifest 同步登记私树 capability，`tools/test-capability-grants.py` 把两枚应用钉入 `$appdata` ledger，并保留 rootfs/跨域负例。

新增 `tools/smoke-app-private-data.py`：host leg 生成 contacts/sms fixture、校验 SHA-256 与 admission、以已验证 GUI8 FAT12 基底追加嵌套 `SBX/CONTACTS` + `SBX/MMS` 数据盘，并记录 `SBX/APPQUIET` owner-domain `NOT_FOUND` 负例；有 ARM64 kernel、EDK2 code flash 与 rootfs.cpio 时，runtime leg 使用 EFI/pflash、独立变量盘和 launcher node-id 语义键链（`berry semdispatch` 同源的 `SEMDISPATCH <node_id>`，不走 QMP 鼠标）分别启动 CONTACTS/MMS，收应用输出、截屏与 outsider 证据。回执 schema=`berry.app-private-data.v1`，host 证据为 `PROVEN`；本次 guest 实跑为 `NOT_PROVEN`：私树 FAT 挂载后 launcher 在 settings/fs 等待处停住，未进入 input poll/SEMTREE；标准 GUI8 公共盘可进入 SEMTREE/click-ready。后续开片 **10.7 fsmgr FAT 私树靴路径（launcher settings/fs 等待）**。

通过 `python3 -B tools/test-capability-grants.py --self-test`、`python3 -B tools/test-fixture-gen.py --self-test`、`python3 -B tools/smoke-app-private-data.py --self-test`、`cargo test --target <host> --manifest-path user/berry-sdk/Cargo.toml` 及 CONTACTS/MMS ARM64 release `cargo check`。实际 EFI/pflash guest 结果随机器固件与构建镜像记录，不将 host 静态证据冒充设备行为。
