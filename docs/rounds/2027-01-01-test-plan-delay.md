### 方向 5/6 声明式操作计划稳态检查（2027-01-01）

原 `snapshot` 稳态实跑两次取屏间等 120 ms，复验却在缺少 `args` 时回落为 0。将正常 `gallery-stable` 回执的 `elapsed_ms` 改为 0 并重算摘要，原判据接受该变异。现预检、执行、复验共用 `stable_delay_ms`；步超时不大于间隔时整份计划在连接前失败。标签快照仍是单帧；显式 `sleep` 仍按调用者给定的 1–5000 ms。

`tools/berry/src/test_plan/tests.rs` 覆盖 0/119 ms 变异、120 ms 证据下限、预检 120/121 ms 分界和首败截断，并重验合法失败回执。总耗时是必要条件，不是可信时间戳；继续要求两次独立取屏序号和相同画面摘要，不授予新的调试或产品权限。

首轮 `cargo nextest run --locked --offline --manifest-path tools/berry/Cargo.toml --target "$(rustc --print host-tuple)" --test-threads 1` 通过 515/515；`python3 -B tools/test-test-plan.py --self-test` 连续两次通过。曾出现一次 WSS 夹具等待超时和本地串口的未完行，独测严格证书断言通过，另测 102 B 串口命令传输用时 13.8 s。保留原等待、原握手和完整命令匹配，不把未完行当成功。这里是宿主 UNIX 串口和回放检查，不把它计为实机 AI 操控。
