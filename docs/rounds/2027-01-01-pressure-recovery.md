### 方向 2/5 压力生产者真实代号与丢回执追认（2027-01-01）

内核每次接受 `PRESSURE_COMMIT` 即更新投影并推进 `PRESSURE_GEN`，并不等待用户态读回。旧生产者从本地 0 起算，在内核已有多代时首写即错代；写后回执失败又被归类为未写，下一拍继续写反而永远落后一代。

现按 `TierReceipt` 先读、完整快照再写、同代回显确认。保留上次本地确认和最多一条已写待确认样本。补读仅占下一完整拍，不另开定时器；输入不齐不读不写，超过预期代不冒领，重复同输入同代不写。未引入新句柄或系统调用；当前设备进程权威源不全，仍不向生产系统补零。

内核独立回执旧解析 `int(marker[0][0])` 取到首个字节的 ASCII 码，例如 16 变成 49。现在只接受一条完整的十进制 u32，验证 0、个位、多位、最大值以及缺行、重复、截断与越界。

宿主真实库：`berry-power` 默认 80 项、`frame-probe` 83 项、tierface 29 项、berry-policy 13 项，另过裸 ARM64 `cargo check`。一次性 EFI 验收：先构建 `just build build-boot` 与宿主 `mkimage`，运行 `python3 -B tools/smoke-tier-consume.py --pressure-only --output DIR`。该腿只在派生归档的 `stdhello` 测试槽使用生产提交器，丢弃一次真实写后的观测，独立用 `berry-policy` 读回；四次写与十次提交器读、同代追认、降档与恢复都要满足。另有 `smoke-tier-loop.py --output DIR` 的内核自检；二者不替代完整面板、真实传感器和多写者并发验收。
