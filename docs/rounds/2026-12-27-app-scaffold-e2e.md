### 方向 7.6 端到端开发流程实证（2026-12-27）

`berry app new` / `mkapp --new` 现在是官方应用脚手架入口：GUI 与无头模板只依赖 `berry-sdk`，GUI runtime/lifecycle 稳定性沿 API 台账保持 `experimental`。`tools/smoke-app-scaffold.py` 在临时工程中完成两种模板的 aarch64 musl 构建、Cargo.lock 固化、Rust mkapp 打包/复验，并对 GUI 源码执行 SDK surface、9.4 import 与 9.5 inline 门；GUI 包另做 manifest 交叉检查，无头包核对 console-only 能力。

真靴腿以 EFI/pflash disposable 卷取证：GUI 从客机 `SEMTREE window id=<ID> title=<ID> control=<ID> control_count=1` 解码唯一控件几何，真实注入指针后只认 `SCAFFOLD stable id=<ID> control=<ID>`，不保留坐标兜底；无头卷由 `bsh` 执行 `run scaffold2` 并核对 `app SCAFFOLD2 up`。回执 schema 为 `berry.app-scaffold.v1`。第三方依赖超出模板依赖、跨硬件与非 EFI 形态仍 `NOT_PROVEN`。

本轮补充两项运行期修复：GUI 脚手架按 Contacts/Settings 生产应用的初始化合同，把固定 BerryUI arena `Box::leak` 到堆上（不能把 `UiMain` 留在任务栈）；ARM64 无头 profile 使用 `etc/dev-loop-debug` + `etc/dev-loop-profile` fixture。另修内核 debug 自检 J17：位号撞车只是地址布局 witness，样本上限由 256 扩至 4096；仍找不到时输出 `PI J17 collision witness absent; skipped address-layout subcase` 并跳过 witness 子项，其余 `holder_hits`/`holder_has` 对拍断言保持不变。

最终 full smoke PASS：GUI launcher SEMTREE → SCAFFOLD1 图标语义点击 → app SEMTREE 控件矩形 `[0,40,168,48]` → 第二次真实 QMP 控件点击 → `SCAFFOLD stable`；headless `run scaffold2` → `app SCAFFOLD2 up`。kernel ELF `17,704,200 B`（修复前 `17,705,368 B`，`-1,168 B`）；`bsh` `623,424 B`（`Δ0 B`）。
