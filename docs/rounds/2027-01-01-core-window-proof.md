### 方向 4/12（2027-01-01）

本轮只修正 x86_64 Core 前台材料的双平台归属门，不把宿主夹具或仿真结果升级为实跑结论。

## 可重复反例（修正前）

在 `X86WindowTest` 的完整正例材料中，把 `vmware/receipt.json` 的 `controller` 和
`firmware` 改成 `VirtualBox SATA Controller` / `VirtualBox UEFI`，原验证器仍返回
`state=review-required, frames=10`。原有 `platform` 字段已绑定到目录，问题是控制器、固件字段与平台相互矛盾时仍能通过。

## 修正

- 沿用原回执格式。`verify` 直接检查控制器和固件字段，VMware 槽出现 VirtualBox/VBox 或 VirtualBox 槽出现 VMware 都报错。无需再填一份同义的平台字段。
- 对应宿主测试覆盖跨平台回执负例，并保留原有原盘、转录、GOP 字形、挑战帧和人工复核
  边界。

## 机检结果

```text
PYTHONDONTWRITEBYTECODE=1 python3 -B tools/test-core-window.py
Ran 14 tests ...
OK
```

同一反例在修正后返回：

```text
vmware: conflicting hypervisor in topology
```

## 证据边界

本轮只运行轻量 Python 宿主夹具；没有运行 cargo、just、QEMU、下载或镜像构建，也没有
接触发行工作流、现存 PR 或派生脚本。修正后的输出仍固定为
`state=review-required`、`boot_verified=false`、`keyboard_verified=false`；本轮没有
VMware/VirtualBox 外部窗口实跑，所以两家外部前台、真实键盘来源和真机仍是
`NOT_PROVEN`。`--image` 的 SHA-256、GPT/EFI/内核/ROOTFS 与 Core 产品内容检查继续由
现有生产验证器执行，未被放宽。
