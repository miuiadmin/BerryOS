### 方向 6/7/9/10 应用身份与 FAT 私树逐字节绑定（2027-01-01）

**裁决与边界**：应用 ID 是授权主体，不是文件名。原清单和派生协议接受尾点，但 FAT 8.3 对空扩展和无扩展使用同一键。现在 `app.id` 保留 1–24B、ASCII 字母数字开头、允许内部点和 `_`、`-` 的既有域，只排除尾点，不改写或迁移既有身份。普通文件及 `SBX` 保留前缀仍按 FAT 语义处理。该修订不拓宽任何能力，也没有给长名新增持久化承诺。

**执行链**：Rust `mkapp`、源索引、设备清单、应用信任记录、BUI 调试授权和请求检查共用 `berry_manifest::valid_app_id`。`APP_RELOAD` 的 32B 帧容量不等于应用标识放宽到 32B。Python 索引与打包器复用一套判据。文件协议保留零依赖，编码和接收端各查一次；`fsmgr` 的租约入表、私有卷投影和物理属主检查也独立拒绝不合格身份，禁止用短名等价替代身份相等。

**机验**：`svcmgr` 108 项含长度 0–25、每位置每字节的协议/清单对拍；`fsmgr/host` 90 项含无效申请不耗槽、合法目录同名文件 FAT16 重挂、保留前缀兼容。清单、信任、GUI 协议、svcctl、fsproto、fsclient、fatfs 共 557 项。Rust/Python 实际打包与旧包复检、索引构造与解析、脚手架及错误信封分别经 `tools/mkapp` 81、`tools/gensourceindex` 34 项；`bctsrun` 288、`berry` 515 项。宿主临时目录需在 Cargo 仓外且路径短，以满足 Darwin Unix socket 长度。`berryassemble` 应在 `just check` 生成真实 `.bap` 后验收。

**复验方式**：沿用 `just test-host` 的目标和入口，独立执行 `tools/test-capability-grants.py`、`tools/test-admission-path.py`、`tools/test-mkapp-syscall-gate.py --self-test`、`tools/wire_ledger.py --check`。实际 GUI 私树双靴另用 `tools/smoke-app-private-data.py --output DIR`，核同卷两次读取、双向不可见和画面。宿主测试不替代真机或四树生命周期证明。
