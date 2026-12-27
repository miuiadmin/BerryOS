### 方向 5.10 GUI8 文本/滑动 semantic guest action（2026-12-27）

## 验收命令（先行）

```sh
cd /Users/murongcheng/code/berryos-gui8actions
git rev-parse HEAD
# 4bba5c9eb17c6d5935be68ca36fb26fa9ae4e1a4

CARGO_TARGET_DIR=cargo-target RUSTC_WRAPPER= \
  python3 -B tools/test-semantic-actions.py --self-test
CARGO_TARGET_DIR=cargo-target RUSTC_WRAPPER= \
  cargo nextest run --locked --offline \
    --manifest-path tools/berry/Cargo.toml \
    --target "$(rustc --print host-tuple)"
python3 -B tools/test-treeq-wire.py
python3 -B tools/gui8-smoke.py --self-test
python3 tools/docs-audit.py --self-test
python3 tools/docs-audit.py --check
python3 tools/selftest_guard.py --selftest
python3 tools/selftest_guard.py
python3 tools/gui_guard.py --self-test
python3 tools/gui_guard.py --edge
python3 tools/testhost_wiring_guard.py --check
python3 tools/testhost_wiring_guard.py --selftest
python3 -B tools/check-berry-naming.py --self-test
python3 -B tools/check-berry-naming.py
python3 tools/writable_globals.py --selftest
python3 tools/writable_globals.py --check
python3 -B tools/libc_surface.py --check
python3 -B tools/libc_surface.py --selftest
python3 tools/gen_abi.py --selftest
python3 tools/gen_abi.py --check
bash -n tools/*.sh
just --dry-run test-host
bash tools/smoke-lockdep.sh --selftest
git diff --check
```

EFI/pflash 语义文本/滑动客机腿在 guest consumer 缺席时保持明确记录：

```text
GUI8 text input EFI/pflash: NOT_RUN
GUI8 swipe EFI/pflash: NOT_RUN
GUI8 guest consumer: NOT_PROVEN
GUI8 generated text/swipe fixture consumed by guest: NOT_PROVEN
```

## 冻结标准与现状审计

- `docs/BerryUI-SEMA1SemanticTreeSidecar-v1.1.md` §1/§14 将 `action dispatch` 列为 SEM-A2 边界；P0 52B 仍是观察投影，不是动作 wire。
- `docs/GUI-8实施设计草案-v1.1.md` 的 GUI8 证据是 virtio-tablet 物理横滑、点击、`GUI8.SMK` 双靴和布局持久化；GUI9 前置只保留 NodeId/语义角色骨架。
- `tools/berry/src/semantic_action.rs` 是宿主离线规划器：请求和 context 各 ≤1024B、`desktop + screen_on + gui8 + production=false` 先于读帧，动作按 `node_id + capability` 绑定，帧号与 SHA-256 同时绑定；先完整解码/投影森林，再核对节点可见、启用、角色、唯一焦点。TextEdit 输入上限为 32B UTF-8，拒控制字节、换行、哨兵词；Swipe 只接 `left/right` 和 Document 节点，不接坐标、距离、时长。失败在读帧前或整树校验前即返回，不输出部分 action。
- 该 CLI 回执固定 `dispatch=node-id`、`status=planned`、`sent=false`、`guest_confirmed=false`、`guest=NOT_PROVEN`；这只是 host plan，不是窗口事件、呈现回执或客机执行。
- `user/bins/berry-launcher/src/frameloop.rs` 的 `sem_dispatch_gate` 仍为 `smoke && !prod_form`，`sem_dispatch_scan` 只重组 `SEMDISPATCH <十进制 node_id>\n`，`sem_dispatch` 只校验 Activate 并走桌面点击路径。没有 TextEdit/Swipe 的 GUI8 guest adapter。
- 同文件 `tree_query_recv` 的 `TextEdit` / `Adjust` 属于独立签名 TREE_QUERY 会话；`user/berry-guiproto/src/tree_query.rs` 现有 `TA/TF/TA2` 域没有 GUI8 Text/Swipe guest action wire。`tools/smoke-treeq-wire.py` 的生产签名双靴也明确不带 `GUI8.SMK`。
- APPDEMO/GUI8 fixture 仍消费物理输入和 Activate-only sentinel。当前树上没有可消费 `berry.semantic-action.v1` 的客机端点，故本轮不把 signed TextEdit、signed Adjust、RFB coordinates 或原始物理 Swipe 记作 GUI8 semantic success。

## Host 证据

- `python3 -B tools/test-semantic-actions.py --self-test`：`PASS semantic actions: 6 deterministic plans, 134 rejections; host only`。
  - 6 项确定性计划：3 个 TextEdit、3 个 Swipe（含满 1024B context 边界）；134 个拒绝变异覆盖 watch/phone/tablet/server-headless、熄屏、production、缺能力、node/frame drift、坏 JSON、重复键、尾对象、坏帧、重复 ID、父环、隐藏/禁用/多焦点、超长/控制字符/哨兵词和 Adjust 伪装。
- `cargo nextest ... tools/berry`：`473 tests run: 473 passed, 0 skipped`。其中语义动作测试 `input_commits_one_whole_value_to_the_focused_control`、`swipe_advances_the_bound_pager_without_a_pointer` 均 PASS；无坐标 fallback。
- `python3 -B tools/test-treeq-wire.py`：12 tests 全部 PASS。该结果仅是签名 TREE_QUERY host evidence，和 GUI8 evidence 分开保存。
- `python3 -B tools/gui8-smoke.py --self-test`：`SELFTEST PASS`，覆盖 `SEMTREE/SEMTARGET`、哨兵精确载荷、常态零标记、Activate/可见/禁用/几何、晚到和看屏幕回归；该结果仍是原 GUI8 Activate/物理输入链，不是 TextEdit/Swipe guest action。

## 原子性与边界结论

- Host planner 在任何 action 暴露前完成 JSON 闭集、capability、frame id/hash、完整森林、节点状态和动作资格检查；坏帧、坏尾、重复/环、超帽、watch/no-screen、能力错配全部整次失败。
- Host BerryUI fixture 的 oversize input 在读取帧前拒绝，旧文本保持原值；Swipe fixture 在 watch 形态拒绝且页号保持 0，desktop 形态只把 node-id 交给 pager，测试不发送 pointer。
- 客机侧没有可接收该协议的 consumer，因此 guest atomic mutation、guest frame-bound commit、guest text/swipe readback 均为 `NOT_PROVEN`；本轮不伪造 EFI/pflash 证据，也不把 host `planned` 升格为 `sent`/`executed`。
- `GUI8.SMK` sentinel-free production path 保持原状；没有新增 sentinel、syscall ABI、P0 位、TREE_QUERY wire、RFB coordinate fallback 或 guest source 改动。

## Common gates

| Gate | 结果 | 备注 |
|---|---|---|
| docs-audit | PASS | self-test 19 变异全红；check 73/73 冻结源 |
| selftest_guard | PASS | 291 tools 件，0 豁免，0 漏接线 |
| gui_guard | PASS | self-test、edge 8/8 图形应用 |
| testhost_wiring_guard | PASS | 138/140 接线，2 条既有理由豁免 |
| naming | PASS | 246 packages / 21 bins，violations=0 |
| writable globals | PASS | 163 entries |
| bash -n | PASS | `tools/*.sh` |
| just dry-run | PASS | `just --dry-run test-host` 展开成功 |
| libc surface | PASS | `rows=869`，check + selftest |
| locks | PASS | `smoke-lockdep --selftest` 8/8 |
| gen_abi | PASS | selftest 69/69；abi-check 49 号一致 |
| product dispatch / verify | PASS | `test-product-image-dispatch.py` 13 tests；`test-verify-product-image.py` 9 tests，均 OK |
| svcmgr budget / steady / rollback / BUI | NOT_RUN | 本轮仅新增 docs，svcmgr 无改动 |
| disk | PASS | 100460564 KB（约 95.8 GiB）可用，超过 25 GiB |

## 变更、尺寸与清理

- 变更仅此文件：`docs/rounds/2026-12-27-gui8-semantic-actions-guest.md`。
- 无源文件、无 syscall ABI、无产品分发、无 svcmgr、无 guest fixture adapter 变更；因此无新增代码尺寸、无 svcmgr 预算增量。
- 收尾命令：

```sh
rm -rf cargo-target out rootfs.cpio rootfs*.cpio tmp
git clean -fdXq
git diff --check
git status --short --branch
git commit -m "docs(round): record GUI8 semantic guest action boundary"
```

提交前净树预期只保留本 round 文档，EFI/pflash 与 guest consumer 结论仍按 `NOT_RUN` / `NOT_PROVEN` 原样保留。
