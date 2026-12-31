### 方向 5/6/7/9/10 调试授权与活动快照同次对账（2026-12-31）

设计：授权取自原会话，不取自包。ARQ 应用、调试凭据应用与目标会话必须一致，凭据的能力代必须等于会话能力代；候选代和能力代互不代替。请求号仍按原语义消耗。先确保可回 ACK，再校验授权、BUI 形状与双缓冲预算，最后才允许渲染/语义回调。拒绝时不得改变活动快照或提交帧。沿用 ARQ1/AAK1；不开放新通道、不替换原生代码。

实物证据从已提交活动槽读取，按请求、代、帧、字节数和 SHA-256 与宿主源逐次对账。拒绝坏包与旧代后要读回旧槽，不能仅统计串口中出现了几次 PASS。BUI 节点数是数据记录数，不是 P0 语义树，更不证明像素已送显。

`7661afcbe` ARM64 TCG 首靴四个槽摘要正确，但第二次稳态行前有演示任务打印的 `uuuuuussssssssd`，严格验收失败。只对本调试夹具增加现有 `opt/berry/demo-face=off` 并要求唯一 `DEMO gate off` 回执，保留内核自测；不在宿主剥去前缀。原噪声、截断行与门控标记缺失/重复均纳入拒例。

同提交 x86 OVMF 用现行配方重建才发现：同时编入 `x86-guest-trace` 和 `x86-guest-blk` 时，前面的 `berryctl` 通配臂吞掉 `reload`，脚本末行仍可由 `echo` 打印 PASS，实际没有 ACK。改为按解析后的第一参数精确分派 `trace` 与 `reload`，两条路径继续各自检查原有授权。不得靠复用旧镜像、只改脚本成 `run berryctl` 或仅数 PASS 绕过此问题。

#### 验收

- `app_reload_mock` 先对原版复现三项红色断言：请求身份错配仍获 Applied、ACK 缓冲不足仍消耗请求、格式或容量拒绝前便触发应用回调。修复后 6/6，覆盖新旧能力代、凭据和应用不符、失败后有效提交、回调先后次序与短回执可重试。`tools/test-dev-loop.py --self-test` 检出 54 个串口变异；旧计数器会接受重复编号和错代稳态。
- `1a2d4823f` 的 `just check`、宿主 `berry` 501/501 通过。`python3 -B tools/smoke-dev-loop.py --arch x86_64 --output <新目录>` 及 `--arch aarch64` 分别走 OVMF/FAT16 和 AAVMF/rootfs。串口 SHA-256：`f1ae8708be47233d49f01684f783aadcfd5329d0518299804c0f5a75b47d9236`、`a9a2c282af48eb9903d84f59f5a38f083c1d99f1e9cfc6fceb12ea4d1b2d0c52`。请求 1–4 各自的状态/代/帧为 `applied 1/1`、`applied 2/2`、`rejected 2/2`、`stale 2/2`；活动槽 SHA-256 前缀依次 `0d44f1f01cca`、`e06221dd9de7`、`e06221dd9de7`、`e06221dd9de7`，两架构一致。
- 重新构建未注入热更标记的 x86 无头原盘，实跑 `tools/smoke-trace-sink.py`：有调试授权时读回 16 条 FAT16 事件，JSONL 序号 0–15，丢失 0；无授权时获得明确拒绝且没有落盘。`trace` 与 `reload` 两条路径没有互授权限。
- ARM64 HVF 双候选另外使用两份**等长** 19 B、各 2 条记录的 BUI，运行 `berry run --product qemu-virt-rich --reload-debug --accel hvf --memory 512 --reload-source a.bui.toml --reload-source b.bui.toml --keep`。`reload-assert` 依次实收 A、B、B、A，活动摘要前缀 `0c325d62ea14`、`938e429d979c`、`938e429d979c`、`0c325d62ea14`，代和帧均为 1→2→2→3。未预装、错槽返回 7，混用离线树返回 2，均未发出请求。只读复核与错帧断言返回 0/8，ACK 总数仍为 4，`serial.sha256` 未改变。该证据不是启动后任意上传或窗口呈现。
