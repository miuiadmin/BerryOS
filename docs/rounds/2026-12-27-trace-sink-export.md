### 方向 5.6 syscall trace x86 FAT16 sink（2026-12-27）

x86_64 OVMF 产品靴接入 5.2 syscall trace 的 0x83 请求块 ABI：`rdi` 指向固定 `X86TraceRequest { version, auth, op, gift, calls, buffer, length, out }`；op=12/13/14 保持原号，记录采用 `berry-telface` 的同一 96B header/96B record codec 与 bounded ring。x86 guest wrapper 通过固定 `__berry_x86_trace_call` 汇编桩发出请求，`check-x86 --guest-trace` 钉住新增 syscall 入口。

fw_cfg 门与 AArch64 同形：x86 legacy fw_cfg selector/data（0x510/0x511）使用原生 `outw key`，恰 `opt/berry/debug-gift=1` 且 `opt/berry/build-type=eng|userdebug` 才 arm；EFI `bsh-start` 路径在启动 shell 前调用 `x86_trace::install()`。trace builtin 先 gift→enable，再以真实 syscall/blk 探针填环，op=12 取回 receipt 后将**完整原字节**写入 FAT16 根 8.3 `SYSTRACE.BIN`（用户路径 `/data/systrace.bin`）。x86 preview 没有 legacy env-gift process handle 时，bsh 使用固定非零 authority token `1`；内核仍拒绝零 auth request。

新增 `berry trace-export`：读取 `berry.syscall-trace.v1` receipt，fail-closed 校验 header、predicate、schema、record、seq、尾界，输出 header JSONL 行及按 wire 顺序的 record JSONL 行；`tools/test-trace-sink.py` 与 `tools/smoke-trace-sink.py` 覆盖坏头/截断/尾垃圾/序列变异和 FAT16 提取。

新增 `just smoke-trace-sink OVMF_CODE OVMF_VARS` 真靴腿：复用 `smoke-bsh-input.py` 的 QMP halt/serial interaction driver，debug leg 内部设置 `BERRY_TRACE_SINK_GATE=1`，随后执行 no-gift production leg；宿主抽取 FAT16 文件并调用 `berry trace-export`，对拍 JSONL header/seq/dropped/count。
证据：`just image-product x86-headless` PASS；真实 OVMF/q35/TCG/USB+virtio-blk 靴（fw_cfg 双门）执行 `berryctl trace --save /data/systrace.bin`，控制台 `dropped=0 count=16`，宿主 FAT16 取件并解码 `seq=0..15`；无 debug gift production 腿回 `berryctl: trace gift refused` 且 `SYSTRACE.BIN` 缺席。ARM64 常驻追踪与真实硬件性能开销仍 `NOT_PROVEN`；VMware/VirtualBox/实机仍 `NOT_PROVEN`。

收尾门：在干净 `main` 基线复跑 `tools/libc_surface.py --check` 同样发现 `docs/berry-libc-surface.json:46` 行号漂移，属于主线既有生成件漂移而非本刀特有；本分支已执行 `--write`，刷新 867 行并纳入提交。