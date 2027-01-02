### 方向 6 热重载测试诚实性：armed 顺序门 + 装载期变异真锚（2027-01-02）

**缺陷一（svcctl-reload armed 顺序门缺失）**：模块 docstring 明定 `eco: reload: armed` **必须先于 LAUNCH**（boot 自检窗末），但 `verify()` 只 `require(armed == 1)` 计数，无顺序断言——armed 出现在 LAUNCH 之后仍判 healthy。**修复**：ARMED 命中时 `require(not launch_seen, …)`；并补**纯宿主合成日志自测**（正例 armed→LAUNCH→domain→stop→respawn→ok 判 healthy；负例 LAUNCH→armed 必须拒），新增 `--self-test` 旗标（`--output` 改为非自测时才必需）。

**缺陷二（bui-load-swap 变异空转）**：`marker-moved-to-loop` 腿以 `fn on_presented(` 为注入锚，但该函数在 **frameloop.rs:1512**、不在 main.rs——`replace` 空转，腿退化为「删标记」（与 marker-removed 重复），:32-34 的「标记先于 desktop::build」装载期顺序门**零变异覆盖**。**修复**：改用 main.rs 真实运行时锚 `frameloop::run(`（desktop::build 之后）注入标记，并加锚在场守卫。证实变异后标记计数仍 1 但位于 build 之后→被顺序门拒（非删标记）。

**机验**：`smoke-svcctl-reload.py --self-test` armed-before-LAUNCH 顺序门 PASS；`test-bui-load-swap.py` 6 变异全拒、基线绿；moved-to-loop 经独立复核为真实后置移动。纯 Python，无构建产物。

**边界**：不改 guest 状态机/受控重启语义（Rust 原生服务只受控重启禁原地换码已定稿）；只加固宿主测试的顺序断言与变异有效性。smoke-bui-reload 的 runtime-log 实读/负例矩阵真模型另案。