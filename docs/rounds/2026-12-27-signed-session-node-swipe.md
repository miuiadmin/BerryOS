### 方向 5.12 签名会话节点绑定 Swipe 真靴（2026-12-27）

在现有生产形 TREE_QUERY 中增加独立 TS v1，`berry-semproto::OP_SEM_SWIPE=0x07` 为 experimental；[线形与授权](../AI工程面设计-v1.0.md#64-签名会话的节点-swipe512)、[复验命令](../../tools/README.md#签名会话的节点-swipe512)。沿用 `noktest`、`prod_form && !smoke`、专用 stdin 通道和 Ed25519。`2w` 必须是有 framebuffer 的显式 desktop，缺锚、错形态、无屏或混配均无 Swipe 权。没有新 syscall、P0 动作位、坐标后备或 GUI8 哨兵。旧 `semantic-action` 仍只规划；Adjust 仍是调页。

最近一次成功交付的编号整帧与现场全树必须同时匹配签名。当前页的代数句柄来自桌面保留树，非请求 ID 强转。私有手势判定器复用 BerryUI 的按下、锁轴、速度环和抬起；两次 MOVE 与 DOWN、UP 共四个样本，四条消息必须全部落在同一节点。预检后一次性交给 `SwipePager::on_msg`，由 DragEnd 决定方向，`tick` 推进吸附。`seq=5` 只回读落定后的新呈现。失败不写页面或共用指针队列；合法请求仍消耗序号。未扩容节点、消息槽或屏幕缓冲；`svcmgr` 的 VER 核对在启动期顺序借用 `CBOX_IN`，保留三片各自的完整容量。

**ARM64 EFI/pflash，QEMU TCG，PROVEN(sim)**：同一干净 WIP `ab980218a0028f03355a303ae880e7536fe847f4` 串行 `just image`，七靴均为 `eco: VER ok ab980218a002`，无 `GUI8.SMK`；在同一 kernel、EFI 和基础 rootfs 上仅替换临时诊断件，逐靴重包 GPT。以下 SHA-256 均为 **commit-bound** 的本次观测（压单提交前，取前 12 位），不是后续构建的金样。基础 MBR `4889e74c925b`、rootfs `9bd5af19305e`、kernel `884116f0b96e`、EFI `ad746d19ca2b`。每靴先验 `seq=2` 短窗 103 B、需 728 B、VMO 未写，再以 `seq=3` 的帧 4、14 条 P0、当前页节点 21 为基准，`seq=4` 派发。

| TS 独立靴 | 客机应答 | 页 / 节点 / 呈现帧 | GPT | 串口 |
|---|---|---|---|---|
| 发现，旧帧占位 | StaleFrame | 0 / 21 / 4→5 | `31ea690f0112` | `ba681cb14de6` |
| 正签左滑，600‰ / 120 ms | Ok | 0→1 / 21→22 / 4→9 | `b4d76f1741df` | `acb3a6b3245a` |
| 正确原文、签名翻一位 | SignatureRequired | 0 / 21 / 4→5 | `e12bf190ee78` | `fafd1de2f29e` |
| 正签旧帧号 3 | StaleFrame | 0 / 21 / 4→5 | `8d1dfa1e722a` | `82e6d2e58741` |
| 正签摘要翻一位 | StaleFrame | 0 / 21 / 4→5 | `7a94b929db76` | `6f1fb50e7243` |
| 正签超限 751‰ | MotionOutOfRange | 0 / 21 / 4→5 | `001b4b459e64` | `aae3c814d0c7` |
| 正签非当前页节点 22 | NoSuchNode | 0 / 21 / 4→5 | `2f9236f34c3b` | `d7adb76ee0b8` |

正例 `launcher: ts node=21 Ok bound=21 vx=-7850`，现场身份、释放速度（px/s）与客户端回读相符，落定后 10 条。编号整帧 `b6b3fa9f7ab0` → `553571a23261`，纯 P0 `f9e82b8e564d` → `3ded548e15d6`，独立 QMP 800×600 全屏 RGB `cca50234a96f` → `a9b6a819bb04`。六个负例都 `bound=0 vx=0`，帧号推进但纯 P0 与 RGB 均逐字节不变。七份 `.ts`、`.pk` 与停机串口经 `berry semantic-swipe-proof` 复验；签名仅认证动作，串口与像素不是设备远程证明。

同一构建另以 `demo_off=True` 复跑旧签名域四靴：Adjust 节点 21 错签 0→0、正签 0→1（串口 `dad509dc48c0` / `78338898d10d`），搜索格 TextEdit 节点 194 错签 0→0 B、正签精确 0→6 B（`88b6f7df9900` / `3416352af6b4`）。均非 TS 证据。正式 `svcmgr` 的 `bss_end=210240`、距固定 pager **2752 B**（门 2048 B）、flat 212992/212992 B。宿主 BerryUI + guiproto 735/735、berry 477/477、berryctl 20/20、launcher 4/4、svcmgr 102/102；旧 CLI 6 份计划、134 个拒绝，TREE_QUERY 脚本 13 测。线账本 87 ops / 7 protos，API1 已重产，语义七项不升档。

**边界**：只证明模拟器的生产形专用桌面会话左滑；右滑、watch/无屏拒绝、截断与保留位变异只验宿主，相关 EFI `NOT_RUN`。GUI8 节点输入和滑动仍 `NOT_PROVEN`，真机 `NOT_RUN`。HVF 会话 `NOT_RUN`（探索靴在 `kernel/src/main.rs:593` 的 `KVA alias check failed` 提前终止，未到启动器；有效取证为 TCG）。早期并行构建出现过 `VER mix`，未计入上表。
