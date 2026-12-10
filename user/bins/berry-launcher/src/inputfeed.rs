//! inputfeed —— 启动器代答输入路由（GUI 根修简报 S5）。
//!
//! 纯状态面（路由判定、缓冲序、驻留期限、登记替换与让位、带内帧让路的判定）2026-12-08
//! 起原样住进 berry-appshell 的 `inputfeed`：launcher 只编得进 musl 目标，它的单元
//! 测试宿主上跑不了，搬过去才进得了 test-host（同 launchgate / settings /
//! launchlayout）。这里只留再导出，调用面不变；通道收发照旧在 frameloop 的 LoopHost。

pub use berry_appshell::inputfeed::*;
