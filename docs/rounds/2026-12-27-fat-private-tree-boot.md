### 方向 10.7 FAT 私树靴路径与应用实读（2026-12-27）

原版 `smoke-app-private-data.py` 在 `APPUI ok n=9` 后 60 秒内缺 `launcher: click ready`，回执 `launcher semantic tree absent`（末尾 `eco: tcps reply`，800×600 截图 SHA-256 前缀 `90b08f580216`）。同参数公共 GUI8 盘也复现。临时跟踪确认 `fsmgr` 已挂 FAT，`GUI8.SMK` GET 成功；launcher 在 `icons::init` 等 extras[2] 的 `APP_LIST`，尚未用 extras[1] 发文件请求。原先要到 `DPGN ok n=4` 后才有清单应答；随后 `SETTINGS.CFG`、`SETTINGS.JSN` 的 STAT（txid 11、15）均正常回 `ST_NOENT`。`bsh: fs selftest: rw64 not found` 是交互相 fs gift 让给 launcher 后的独立现象。仅换修复后的系统镜像复核原数据盘（SHA-256 前缀 `7ed5eb2cd35e`，无 `SETTINGS.CFG`、无键盘、默认演示开、800×600），从 `APPUI` 到 `launcher: click ready` 实测 45.68 秒，此时 `DPGN` 尚未完成。

`svcmgr` 在归档走查释放窗口后、长自检前非阻塞处理一帧，只允许 LIST；不提前开放 SPAWN，不增加常驻 `.bss`，正式配方距 `0x34000` 余 2088 B。launcher 补齐存量布局未列的在册图标，键盘接回 `HostHooks::on_key`，语义格的中心命中按同格子节点认领。两应用兼容生成器排序后的 JSON，仍只走声明的 `$appdata` 和 SDK Storage；非生产串口只转发带标记的摘要，不输出姓名与号码。`fsmgr` 仍是唯一挂载方，未增 ABI。

`python3 -B tools/smoke-app-private-data.py --output out/after`：原包、seed 17、同一 FAT12 卷、两次 ARM64 EFI/pflash。修复 `runpy` 影子字典导致 `demo-face=off` 未传入的问题，挂真实 virtio 键盘，经 qcode 输入节点指令，无指针兜底。两靴 `LAYOUTW ok` / `LAYOUT ok n=2` 早于 `DPGN ok n=4`；均见 `launcher: input poll armed h=65545`、`launcher: SEMTREE end n=16 p=4`（Contacts、Messages 同帧）及 `launcher: click ready`。`berry.app-private-data.v1` 的 guest 为 `PROVEN(sim)`：

- `launcher: SEMDISPATCH 285 ok` → `eco: app CONTACTS it 03` → `app CONTACTS: contacts: records n=3 [appdata]`、`app CONTACTS: contacts: outsider MMS not found [appdata]`、`app CONTACTS: contacts: first frame [appdata]`。QMP 736×1280 可见 Test644B、Test4674、TestC8DA 三行。
- `launcher: SEMDISPATCH 51 ok` → `eco: app MMS it 03` → `app MMS: mms: conversations n=1 [appdata]`、`app MMS: mms: outsider CONTACTS not found [appdata]`、`app MMS: mms: first frame [appdata]`。同档 QMP 可见一行 `555-0101`、`Test SMS 1ddb4fcdd7c6d93a`。

宿主 `fsmgr` 86 测包含带私树重挂时公共布局与偏好读写、根隐藏和跨属主缺席；`svcmgr` 97 测含原清单只授 Sandbox 和生产静默。此回执不证明应用编辑后跨靴回读；实机 `NOT_PROVEN`。

128 MiB `smoke-tier-consume.py` 桌面回归另定位到 7.6 的 PI J17 自检。`7801450d7` 原装双靴通过，`eab311e0f` 已报 `eco: launcher spawn`；三件 GUI ELF 的程序头表都止于 568 B，未越 4096 B 首窗。临时分诊证实是 `spawn_nomem_take` 命中：4096 个样本端点留在常驻测试表，J17 前后实测多占 4612 页。改用局部表，65 个活端点必有一对落在相同的 64 位预筛位图槽中；只迁移其中一个端点，三表 × 60 键无条件对拍，最后清表并断言零在用槽。实测留存降至 0 页，原装双靴恢复 `WMSUB ok`、`LAUNCH ok` 与三条一致的 G1/E2 投影，未调整内存或装载窗口。

按 7.6 完整卷复查时，DTB 自检 M10 的动态物理页恰可落在 dtc 样件固定的 initrd 区间内；此时生产解析器按约只丢弃 initrd。原样件改为核对真实相交关系，再以移到下一页的区间无条件验证合法臂和越窗拒绝臂；生产解析器不动。`smoke-app-scaffold.py` 原装 GUI 靴 `ktest done` 后通过两级语义选择及 `SCAFFOLD stable`；无屏腿也通过。

5.8 验收漂移修正：`tools/smoke-app-grants.py` 不再假定 MMS 无文件授权；先核实 CONTACTS 和 MMS 仅申请 `fs = ["$appdata"]`，再把副本中的 MMS 改为申请 `rootfs`。原 CI 直靴与 `--efi` 的 EFI/pflash 三靴共用同一验收：原包 `APPUI ok n=9`，两份单包变体分别只见 `eco: app MMS fs denied`、`eco: app TERMINAL content denied`，均为 `APPUI ok n=8`。
