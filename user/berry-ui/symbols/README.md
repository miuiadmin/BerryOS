# 系统符号包

全系统一份的界面符号（应用内图标）。`BerrySymbols-Regular.bin` 由 `tools/gensymbols.py` 从
`svg/` 里的矢量源光栅化生成，登记在 `tools/rootfs-manifest.toml`（系统盘条目
`symbols/BerrySymbols-Regular.bin`）；服务管理器把它接在字库后面装进同一枚只读 VMO、映进
每个图形进程，界面库按图标号与请求尺寸取蒙版（`user/berry-ui/src/symbols.rs`）。应用
二进制里不带符号表。

- 矢量源是本仓自绘的原创几何（不是外部资产）：二十四单位画布、线宽二、圆头圆角。十三枚
  与界面库的约定图标号（`berry_ui::pattern::icons`）一一对应——返回、勾、加号、刷新、
  主页、四格、设置、星（实心与空心）、删除、闪光、翻转、地球。逐枚几何见
  [`svg/README.md`](svg/README.md)。
- 尺寸三档：二十四、四十八、七十二像素——悬浮按钮的图标、步骤点与下拉指示、二十四 vp 的
  图标节点（密度三）。蒙版按请求的尺寸出，不做运行期缩放：改了模式件的图标尺寸，先在这里
  加一档（生成器的 `SIZES`），库内测试 `symbol_sweep` 会先红。
- 蒙版按墨迹框裁存，包里没有颜色：运行期由节点的前景色着墨。
- 再生成：`python3 tools/gensymbols.py`；人眼看过新蒙版之后 `python3 tools/gensymbols.py --pin`
  重钉黄金哈希；`python3 tools/gensymbols.py --selftest` 接在 `just test-host` 里。
