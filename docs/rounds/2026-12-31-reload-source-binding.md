### 方向 6.12 reload 源码绑定（2026-12-31）

`berry dev reload-assert --source` 现在只在发送 `berryctl reload` 前完成三方对账：`tools/mkbui.py` 编译字节、run 目录记录的 `reload-fixture.bui`、以及 `rootfs-reload-debug.cpio` 中由 ARM64 bsh `cpio_find` 实际消费的 `/etc/APPDEMO.BUI` 成员必须逐字节相同，`run-desktop.json` 还须证明 APPDEMO、`rootfs-reemit`、guest_path、fixture/initrd 路径和 SHA-256。不同候选、非 fixture 路径、错误身份、缺失或不完整元数据均在发送前以 `source binding NOT_PROVEN` 失败，不把别的 ACK 归因于新源码；该命令不会把任意主机文件上传进客机。

`berry dev reload-assert APPDEMO --run RUN --assert status=applied` 在无 `--source` 时保持只读：只观察既有 applied ACK/semantic-stable，不自动重发 run fixture。无 live run 的离线源码回执也明确标为 `NOT_PROVEN`。`run-desktop --reload-debug` 持久化已验证绑定对象；guest 适配仍复用双架 bsh 既有路径和 APP_RELOAD wire，不新增权限、syscall 或 wire。

宿主直接复用 `berry_loader::cpio_step` 与 512 B 开窗，测试用真实 `mkcpio` 按页编码，而非普通 newc 的 4 B 垫料。覆盖跨页前置成员、重复目标、缺尾、链接、同包成功、不同包/非 fixture guest_path/错误身份拒绝、无源码只读 ACK 与路径遍历。证明范围限本次 run 的 rootfs 实物与 ACK 元数据；真实整树语义、第三方应用及硬件仍不宣称。

`a2bb02f6a`：`cargo nextest run --offline --locked --manifest-path tools/berry/Cargo.toml --target "$(rustc --print host-tuple)"` 496/496，0 跳过。另在 ARM64 HVF 实际运行 `berry run --product qemu-virt-rich --reload-debug --accel hvf --memory 512 --keep`。在该会话目录内通过相对路径给出不同 TOML，返回 7、未发请求；再用 `--source reload-fixture.bui.toml --assert status=applied`，候选与内嵌 BUI1 的 SHA-256 均为 `e913a5d7810c0c19554418006f89ecb91f4ca89fe84c74b4a0f57a02025e1139`，`request=1 generation=1 frame=1` 且同帧稳态。无源码复核返回 0，断言 `generation=999` 返回 8。两次只读操作不重写 `serial.sha256`，整段日志仍仅一个 ACK。会话、镜像及构建目录已回收。
