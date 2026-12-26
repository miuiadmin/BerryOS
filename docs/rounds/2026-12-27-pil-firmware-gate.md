### 方向 3.5 PIL 固件契约可机检静态门（2026-12-27）

依据 BSP §3.3 增加 `tools/check-pil-firmware.py` host-only 门禁与 `tools/fixtures/pil-firmware/` 合成夹具。门禁盘点 SoC、Board 与 vendor-bridge 包下的 `fw/<subsys>/` 载荷，核对 `.mdt`/`.bNN` 配对、`.mbn` 完整载荷、ELF magic 排除、`[blob]` 五字段及命名 `release.lock.toml` 时的逐文件 SHA-256/size 锁；同时拒绝内核 `include_bytes!`/`include_str!` 引入固件和带 `reserved-memory` 标签的硬编码 carved-out 地址。`--self-test` 运行正例并覆盖锁缺项、摘要/大小漂移、披露缺字段、内核编入、缺段/孤儿段、目录越界、ELF 伪装与保留内存常量等负例；默认库存为 0 时仍报告静态 host-only 结果，不声称真实 PIL loader、PAS/SCM、协处理器启动或运行期 DTB 授权。
