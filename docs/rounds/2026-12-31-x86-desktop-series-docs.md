### 方向 文档收口 x86 桌面运行链与可插拔桌面系列（2026-12-31）

本轮只做文档收口，不修改 x86 运行时代码、产品配方或冻结的 `docs/轮次实施记录.md`。现行真相集中到[《x86 桌面运行链与可插拔桌面》](../x86桌面运行链与可插拔桌面-v1.0.md)：从 GPT/EFI、`svcmgr` `StartTxn`、ServiceFb 帧租约和逆序回滚，到 x86 receive/wait、Links 单槽、processargs `hs[4..7]` 映射、signed TREE_QUERY、键盘唯一所有权、launcher relay、代际 hot stop/start、签名层事务和 `.got` 布局后的内核尺寸门，均按当前源码与已观察回执分层记录。

## 变更

- 旧的 `docs/x86可插拔桌面设计-v1.0.md` 保留为历史计划与 4.13/4.14 证据，头块标为 `Status: superseded` 并指向统一标准；不重写其正文事实。
- 12.9a–12.9k、4.13、4.14 受影响 round 只在条目边界追加现行标准指针；`docs/rounds/README.md` 明确 rounds 是历史证据层。
- `docs/索引.md` 新增统一标准现行权威行、把旧设计稿标为已被取代，并更新文档计数；`docs/虚拟机镜像与验收矩阵.md` 的 x86-desktop 行改指统一标准，保留 `PASS`、`NOT_PROVEN`、`NOT_RUN` 的逐项边界。
- 新增 `tools/check-x86-desktop-doc-citations.py`：解析统一标准的本地 Markdown 链接与 ``path:line``/``path:start-end`` 引用，检查文件存在和行号范围；`--self-test` 通过基线、越界和失链三腿，并接入 `just test-host`。

## 现行回执与边界

- 文档主门：`python3 -B tools/docs-audit.py --check` 与 `--self-test` 通过；docs-audit 回执为 `settled_checked=73/73`、`index_files=210`、`rounds_files=76`、`ledger_files=56`。
- 引用门：`python3 -B tools/check-x86-desktop-doc-citations.py --check` 和 `--self-test` 通过。
- 接线门：`selftest_guard` 通过（294 tools、0 漏接线）；`testhost_wiring_guard` 通过（140 成员、138 已接线、2 个既有带理由豁免）。`check-berry-naming`、`check-public-names`、`writable_globals`、`libc_surface`、`gen_abi`、`wire_ledger`、`check-workspace-locks` 和 x86 static gate 均保持绿色。
- `test-product-image-dispatch.py` 13/13 通过；`just --dry-run test-host` 可完整展开。未在本轮重新构建产品盘或启动 QEMU；历史 OVMF/TCG receipt 仍按各 round 原始观察时点引用。

## 明确不宣称

GUI8 `SEMTREE` dump、QEMU i8042 完整逐键焦点文本、USB HID、客机内 installer、生产按需控制面、运行期动态窗装载/卸载、run-dir producer、桌面稳态、真机、VMware/VirtualBox 仍按统一标准和矩阵记 `NOT_PROVEN`/`NOT_RUN`。12.9i 的 `semtree=PASS` 仅是 signed TREE_QUERY 会话；4.13 的热停/热起仅是 marker + UserDebug fw_cfg 夹具；4.14 的安装/卸载是宿主事务与客机层文件可见性证据。
