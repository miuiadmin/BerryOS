### 方向 5.11 GUI8 semantic actions host consumer（2026-12-27）

后续：[5.12 签名会话节点 Swipe](2026-12-27-signed-session-node-swipe.md) 已在独立生产形 TREE_QUERY 取证，未改变这里的 GUI8 边界。

本轮把既有 `berry.semantic-action.v1` 规划器接到一个确定性的 BerryUI
host fixture consumer。它只接收 `node_id` 和独立的 node-scoped capability：
TextEdit 以整值提交到已聚焦的 Input/Edit 节点，Swipe 以 `left`/`right`
驱动已绑定的 `SwipePager` 页切换；实现没有坐标、距离、时长、指针回退，也
没有新增 syscall/ABI、P0 位、哨兵或 guest transport。预检在读取帧之前执行
desktop、亮屏、非生产、GUI8、schema、节点能力和文本限制；随后同时验证完整
P0 森林、帧号/SHA-256、节点结构与状态，任一坏 JSON、超限、过期、watch/无屏、
隐藏/禁用/漂移或能力错配都整次失败且保持 fixture 原值。

## Host CLI contract

`berry semantic-action-consume --fixture input|swipe --request REQUEST --context CONTEXT --frame FRAME`
是薄 CLI 包装：只读取三个离线文件，构造固定 BerryUI fixture，并直接调用
`semantic_action::consume_fixture_paths`；它没有第二套 parser、状态机或设备/IPC
路径。成功 JSON receipt 固定标识 `source=host-fixture`、`target=host_fixture`、
`dispatch=node-id`、`status=consumed`，同时明确
`guest_dispatch=NOT_RUN`、`guest_dispatch_reason="GUI8 has no semantic action consumer"`
和 `guest=NOT_PROVEN`。同一输入两次输出逐字节相同；失败返回 protocol code 7，
不生成 consumed receipt。

## Observed host evidence

- `CARGO_TARGET_DIR=cargo-target RUSTC_WRAPPER= cargo nextest run --manifest-path tools/berry/Cargo.toml --target aarch64-apple-darwin`：476/476 tests passed（基线 473/473，净增 3 个测试）；新增测试为 `consumer_commits_text_only_after_the_complete_frame_and_preserves_old_text_on_reject`、`consumer_rejects_malformed_oversize_stale_capability_and_watch_without_mutation`、`consumer_swipe_is_node_bound_and_page_transition_is_atomic`，既有 `input_commits_one_whole_value_to_the_focused_control` 与 `swipe_advances_the_bound_pager_without_a_pointer` 继续 PASS。
- `CARGO_TARGET_DIR=cargo-target RUSTC_WRAPPER= python3 -B tools/test-semantic-actions.py --self-test`：`PASS semantic actions: 6 deterministic plans, 134 rejections; host only`；CLI matrix 复验 input/swipe receipt 自标识及坏 JSON、超限、帧漂移、能力错配、watch/no-screen 拒绝。

## Exact guest boundary

以下证据在本轮明确保持为非结论：

```text
GUI8 text input EFI/pflash: NOT_RUN
GUI8 swipe EFI/pflash: NOT_RUN
GUI8 guest consumer: NOT_PROVEN
```

host fixture receipt 永远不升格为 guest success，`guest_dispatch=NOT_RUN` 也不
代表发送或执行。签名 TREE_QUERY `TextEdit`/`Adjust` 会话、原 RFB input、以及
GUI8 现有 Activate-only `SEMDISPATCH` 是彼此独立的协议/证据，均不是本 consumer
的 TextEdit/Swipe guest adapter；本轮没有 guest、launcher、svcmgr、EFI/pflash
或 sentinel 变更。

## Gates and cleanup

最终树上的 cheap gates、`just --dry-run test-host` 接线审计、工作树清理和磁盘
回执在提交报告中按本次运行的实际数字记录；未在本轮观察到的 guest/ARM64
consumer 结论继续标为 `NOT_PROVEN`/`NOT_RUN`。
