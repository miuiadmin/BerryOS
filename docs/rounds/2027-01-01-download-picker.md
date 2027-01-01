### 方向 4/11/12 下载中心：按架构交付可直接下载的通用原盘（2027-01-01）

**复现**：原页面枚举的是 `preview`、`diagnostic`，渲染字典却使用 `core-preview`、`diagnostics`。Chrome 点击 x86_64 后只显示纯 Shell 卡并抛错。现有脚本里的数组检查没有执行页面，未能发现该问题。

**修复**：`release_assets.editions_for` 决定这一版有哪些磁盘；`download_center.disk_plan` 以变体为键，显式排除独立 `.data.img` 后要求唯一系统盘。构建时生成原盘链接、架构与校验表，脚本只切换可见性；禁用脚本仍有全部直链。`Core` 两种架构进 `bsh`；`Core Preview` 的 `mini>` 和 Diagnostics 不替代命令行产品。VMDK/VDI 仍是本地容器，不加入发行附件。

`beta_status`、站点与单版下载共用发布状态、完整 `refs/tags/` 与成功工作流检查；拒绝错误仓库、浮点或布尔作业号、标签移动。站点建成后再验附件身份，下载计数变化不算资产替换。总纲与切片池移除写死的“当前版本”，`docs-audit.py` 约束动态查询入口，历史记录保留原实测版本。

**验收**：

- `tools/test-download-center.py` 12 项，`tools/test-release-assets.py` 31 项，`tools/test-browser-disk.py` 22 个 QEMU 对照，文档 73/73、27 个变异。实际 Chrome 验 beta.15、.16、.23 夹具，按钮始终指向 ARM 的负例失败。
- `python3 -B tools/build_download_site.py <新目录>` 实取已公开的 [v0.2.1-beta.23](https://github.com/miuiadmin/BerryOS/releases/tag/v0.2.1-beta.23)（`d1137be07aaaf7ea953fe6943cd9c2703f29254a`，作业 `53043654086`），完整核对 23 件共 391211743 B。五张系统盘加独立数据盘，非六张启动盘。`check_download_picker.py` 对构建的实际页面验证 ARM → x86 → ARM → x86 可见标题、系统盘与校验链接；浏览器临时副本和所有下载已清理。无需新增标签。
- Pages 上传前执行同一浏览器检查，部署后仍对账记录与整页摘要。只证明附件、页面和已记录的来宾证据一致；不把容器对照或网页成功算成新一轮 VMware / VirtualBox 实靴。
