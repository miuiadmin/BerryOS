### 方向 11.5/12.10 Beta 发布闭环：多平台 raw IMG 清单、版本/提交/工件对账（2026-12-27）

新增 `tools/beta_release.py`，输出 `berry.beta-release.v1` 机读回执并提供离线
fixture rehearsal。回执固定绑定 `0.x.y-beta.N`、`refs/tags/v...`、精确合入
`main` 提交、成功 Actions run、五个 workflow artifact 名和五枚 canonical raw
IMG 的大小/SHA-256：ARM64 desktop/shell，以及 x86 shell-preview/headless/desktop。
每个 `build-record.json` 的 commit/run/version/event/ref/repository 均逐字段对拍；
篡改、错 tag、错架构、缺件和 VMDK/VDI/QCOW2 转换件均为拒绝负例。

tag attach 先以 `mainline_gate.py --json` 固化四个 public-main CI job 的同 SHA
成功证据，再生成闭环回执；回执另存 workflow artifact，不自动打 tag、push 或公开
Release。raw IMG 是唯一发行变体，hypervisor conversion 只记
`NOT_VARIANT`；VMware/VirtualBox 前台启动与交互继续 `NOT_PROVEN`。
