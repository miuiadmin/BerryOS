### 方向 4.17b x86 常驻桌面控制页借用与擦除取证（2026-12-31）

沿用[常驻会话首片](2026-12-31-x86-persistent-desktop.md)及[现行标准 §5.3](../x86桌面运行链与可插拔桌面-v1.0.md)。`stale=17/17` 仍只点算 GUI 的原名；init 的控制页由内核另行核验。显式变体、精确 marker、UserDebug 双门和 crash/hotplug 互斥条件不变。默认盘不编入控制页或这些串口行；本片没有生产授权、新 syscall 或新 wire op。

#### 控制页与一次性 env

- `bsh_session.rs` 的 `Control` 归一次 boot 所有，cohort 独占借用。先预留无活别名引用的槽，再建立 fbinfo。`bsh_control.rs` 的 `Loan` 只对原 init、原名及其自有 backing、live 且未映射、大小恰为 8 B、权限恰为 READ 的槽构造 env。首收仍是两个 bootstrap gifts。仅当 `receive_env` 的第二收复制成功才记已授出，失败可重试，成功后不再发送。串口不打印 env 或句柄值。
- `bsh_supervisor.rs` 在直接 VMO 操作、spawn 向量及 Links 附件进入复制或转交前调用同一策略。只放行已收 env 的 init 对原名的非空、无溢出、窗内读；写、映射、复制、提前关闭、转交和经另一名访问同一 backing 均被拦下。普通 VMO 仍按原规则处理。
- COM1 锁存后，只有实际完成 8 B 读拷贝才记 `stop=read`，不在 `X86 desktop stop requested` 与 `svcmgr: desktop stop accepted` 间插行。cohort 返回时即使 init 失败也退槽并擦除完整 4096 B，逐字节易失读回，复查空槽和别名。残留别名也撤销，但该次释放记失败；未证明锁存读的擦除不冒充正常停止。

#### 变体串口判据

`berry.x86-desktop.v8` 仅在常驻两腿增加 `evidence.control_page`。首行必须在 `X86 bootstrap svcmgr gifts=2` 之后、`svcmgr: GOP fbinfo` 输出之前；末行在 `svcmgr: preload rolled back`、`READY_DIAG` 之后且在 `X86 init grants revoked` 之前。每腿恰两条，先后如下：

```text
X86 desktop control loan=granted owner=init bytes=8 rights=read env=once
X86 desktop control release=revoked stop=read slot=empty page=zero
```

```text
X86 desktop control loan=denied env=none
X86 desktop control release=none slot=none page=none
```

正腿还需原 READY、键盘与签名读回、COM1 停止、逆序拆除及控制台回显。负腿在同盘关闭 UserDebug，核对首收后确无待发 env、未借页、未锁存，仍需活跃期写入停止命令无效及有界探针正常拆除。`persistent_gate_negative=PASS` 不将整体 `NOT_PROVEN` 升格为稳态成功。无声、伪造或泄露 env、错序、重复、权限或尺寸错误、未读锁存、未擦除、关门腿出现授出等变异均不通过；旧变体串口缺两行须重新取证。

#### 宿主与合批实靴结果

宿主 `rustc --edition 2021 --test arch/x86_64/src/bsh_control.rs` **7/7 PASS**；另以临时内存槽和模拟 UART 驱动实际 `bsh_session`、`bsh_channel`，含上述 7 项共 **21/21 PASS**。`python3 -B tools/smoke-x86-desktop.py --self-test` **PASS**（合成串口与 PPM）。

合批盘 `e22a1bca833d40e902e2d4b5236e79a5b04a504296b2433e43700b6c8f2044c8`，OVMF/TCG 同盘串行：正例串口 `2c1cbc31e07cb07d…`，`granted/erased/ordered/valid=true`；关门负例 `bce543a63ee84ab3…`，`denied/absent/ordered/valid=true`。两次 `env_exposed=false`，按原盘 `--verify` 均通过。负例有界退出，不将整体状态 `NOT_PROVEN` 升为成功。权限变异是宿主验证，来宾证据只及本次实际借出、读取、回收和关门行为。复验命令：

```sh
export CARGO_TARGET_DIR="$PWD/cargo-target" CARGO_BUILD_JOBS=4 RUSTC_WRAPPER= PYTHONDONTWRITEBYTECODE=1
X86_DESKTOP_SESSION=persistent just image-product x86-desktop && just verify-product-image x86-desktop
for leg in persistent persistent-negative; do
    out="out/logs/x86-control-$leg"
    python3 -B tools/smoke-x86-desktop.py "--$leg" --output "$out" &&
        python3 -B tools/smoke-x86-desktop.py "--$leg" --verify "$out" || exit 1
done
```
