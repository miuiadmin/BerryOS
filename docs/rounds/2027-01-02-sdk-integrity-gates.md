### 方向 7/8 SDK 完整性门：漂移门真测 + 账本写回字段保真（2027-01-02）

**缺陷一（check-sdk-current 自测空转）**：`self_test` 的 9 个变异一律经 `check_texts(m, changed, r)` 塞进 **python 槽**——manifest/rust 共 5 腿只是因 `parse_python` 解不出 manifest/rust 文本而拒，**manifest/rust 漂移门从未被真正考验**（拆掉对账自检仍绿）。**修复**：变异记录槽位（0=manifest/1=python/2=rust）按位回灌 `check_texts(*args)`，并加 no-op 守卫（锚缺席即 `SystemExit`，防静默通过）。修后 rust-sdk/rust-abi/manifest-abi 真正命中跨源漂移门。

**缺陷二（sdk_ledger 写回丢字段）**：`toml_text` 只序列化固定 9 键 + cfg + breaking + dict 子表，保留条目的**额外标量字段**（备注/证据引用等）在 `--sync` 写回时静默丢失，违背「已有条目字段原样保留」合同；`assert_sync_keeps_levels` 只比内存 dict 抓不到（kept 同字典恒等）。**修复**：`toml_text` 在 breaking 之后、`[item.*]` 子表之前按类型保真序列化额外标量（str/int/bool/其他），子表前落标量以守 TOML 归属。

**机验**：`check-sdk-current.py --self-test` 9 变异全拒（真槽位）、正常门 match=True；`sdk_ledger.py --selftest` 10 腿全绿（新增「额外标量 str/int/bool 经 toml_text 写回往返逐字保真」断言）；实账本 `--check` PASS（171 ui + 54 berry_sdk）；`docs-audit --check` 73/73。纯 Python，无构建产物。

**边界**：不改 SDK_CURRENT/ABI 数值、不翻稳定性档位、不动已定稿升档门；只加固自测有效性与写回保真。