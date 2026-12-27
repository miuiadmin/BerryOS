### 方向 6.6 分层热重载闭环（原生服务层）（2026-12-27）

`berry dev-loop --service <child>` 新增宿主原生服务状态机：候选 RustStaticElf
必须先过 ELF 准入，再复用 6.3 的 generation/health 状态机；提交前不触碰旧
进程，坏 ELF 响亮拒绝并保留旧服务。`tools/smoke-dev-loop-service.py` 编译两代
`warm-count` 变体，逐代 rootfs re-emit，ARM64 EFI/pflash 复用 6.3 受控温重启
路径并对拍健康与新行为；self-test 覆盖两次迭代、生产无入口、陈旧请求和坏 ELF
回滚。回执固定 `berry.dev-loop-e2e.v1`、`layer=native-service`、
`transport=rootfs-reemit`、`iterations=2`。范围仍限非生产 sentinel；真实设备与
任意第三方服务为 `NOT_PROVEN`。
