### 方向 5/6 SDK 热重载 ACK 与稳态回执配对（2026-12-31）

沿用 6.7/6.9 调试通道。ACK 未携应用名，`berry dev reload-assert --run` 只接受现有 bsh 适配器的 `APPDEMO`。实时窗口只认下一请求的一条 applied ACK，随后须有同 generation、同 committed_frame 的 `semantic-stable … nodes=ok`；只读复核共用解析器，重复、逆序、残缺或串代均失败。新请求重放相同 BUI 可保持代和帧。断言与摘要使用同一份串口快照，不再借 launcher 树或查询完成行作证。

门：`tools/berry/src/reload_assert/ack.rs` 可用 `rustc --edition=2021 --test` 单文件验证；`just test-host` 既有 berry 腿收纳 `reload_assert` 错应用、旧树、谓词失配 rc=8 用例。仅宿主元数据合同；P0 仍须显式离线输入，不证明完整语义、真机或新增生产权限。

`cargo nextest run --offline --locked --manifest-path tools/berry/Cargo.toml --target "$(rustc --print host-tuple)" --lib`：408/408 通过；这是库测试数，非客机操作次数。
