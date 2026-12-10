# 字库源

随镜像发的系统字库有四份（字表、特性与回落路由见 [gfx 总体设计](../../../.agents/plans/gfx/design.md) 第四节第 4 条，裁决见[架构决策](../../../docs/架构决策.md) #108），都登记在 `tools/rootfs-manifest.toml`；来源、字节数与指纹登记在[第三方资产清单](../../../docs/第三方资产清单-v1.1.md)。字源都不入库，生成器里钉着字源的字节数与 sha256，对不上就拒。

- `BerrySansSC-Regular.otf`：桌面的主字库，汉字、拉丁文与符号用它。源是思源黑体 Source Han Sans SC Regular（Adobe，发布标签 2.001R，SIL OFL 1.1，保留字体名「Source」）。产物是源字库的修改版：字表是 ASCII 0x20 到 0x7E、GB2312 全部 6763 个汉字、《通用规范汉字表》一级字表 3500 字（与 GB2312 相差八十九字，字表见同目录 `cjk3500-frequency.txt`）、GB2312 符号区与常用全角符号，加 Latin-1 补充、拉丁扩展 A、符号区与零散码点；特性留 `ccmp`、`liga`、`kern`；破折号 U+2014 取简体形；去掉提示。按保留字体名条款改名——族名 Berry Sans SC、内名 BerrySansSC-Regular——版权与许可两段声明留在字库的 name 表里。服务管理器第一次拉起图形进程时把它拷进一枚常驻的 VMO，之后每次拉起按只读档映射进进程，物理页全系统一份（`user/bins/svcmgr/src/fontgift.rs`），应用不自带字体表。生成：`python3 tools/genvectorfont.py <源字库路径>`；自检 `--selftest`（零依赖）；漂移守卫 `--check <源字库路径>`。生成与漂移守卫要宿主侧的 fonttools。守卫测试：`user/berry-text/tests/font_asset.rs`。
- `NotoSans-Fallback-Regular.ttf`：回落字库，管主字库不覆盖的拉丁扩展各区、希腊文、西里尔文与组合用记号，自带 ASCII 与 Latin-1。源是 Noto Sans 可变字体（The Noto Project Authors，SIL OFL 1.1，没有保留字体名，产物不改名）。
- `NotoSansArabic-Regular.ttf`：阿拉伯文，整形特性留全。源是 Noto Sans Arabic 可变字体。
- `NotoSansHebrew-Regular.ttf`：希伯来文。源是 Noto Sans Hebrew 可变字体。三份回落字库都由 `tools/genfontfallback.py` 先定格在字重 400、宽度 100 再取子集；生成、自检与漂移守卫（`--check <字源目录>`）三个口与主字库的生成器相同。三份现在只登记在系统盘里，还没有进程读它们——等字体回落链接线。守卫测试：`user/berry-text/tests/font_fallback.rs`。
- 许可全文：`OFL-SourceHanSans.txt`（主字库的字源）、`OFL-NotoSans.txt`、`OFL-NotoSansArabic.txt`、`OFL-NotoSansHebrew.txt`（三份回落字库的字源）。
- `NotoSansCJKsc-Regular-ASCII.otf`：Noto Sans CJK SC Regular 的 ASCII 32..126 子集，SIL OFL 1.1；来源 `https://github.com/notofonts/noto-cjk` @ `f8d157532fbfaeda587e826d4cd5b21a49186f7c`；只作宿主构建期生成 ASCII 点阵的源（`python3 tools/genhdfont.py user/berry-gfx/fonts/NotoSansCJKsc-Regular-ASCII.otf`）；点阵烘好了随源入库，这一档在设备上不读字库。许可见同目录 `OFL.txt`。
- `NotoSansCJKsc-Regular-Desktop-ZH.otf`：同一张字库的 ASCII 加 16 个桌面汉字的子集，SIL OFL 1.1；只作 berry-text 测试的样本（`user/berry-text/tests/`）。
- `cjk3500-frequency.txt`：3500 个常用汉字的字频序，子集化工具的参考字表。
