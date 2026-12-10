# OpenHarmony 状态栏 / dock 资产源

- `signal.svg` / `wifi.svg`：来自 `openharmony/applications_systemui`
  @ `413f701448a7923a18a761e3cb54f0b871cfef40`，Apache-2.0。
  源路径见 `docs/第三方资产清单-v1.0.md`。同名 `.png` 是各自的光栅化件
  （带抗锯齿的透明度通道）。
- `battery.svg`：BerryOS 按 OpenHarmony `batteryPic` 官方几何复刻
  （body/gap/head/border/padding 尺寸，3x 折算），非复制商业资源；
  `.png` 同上是光栅化件。
- 状态栏的排布（2026-12-02 起，owner 定的主流手机排布；2026-12-03 起屏面只显
  时刻、时区不上屏，左右留白 16vp）：时钟在最左；右边从右往左是电池、蜂窝
  信号、WiFi——装配在 `user/berry-appshell/src/scene.rs`
  （右组次序 `STATUS_RIGHT_ICONS`）。此前是 `StatusbarConfig.ts` 的官方顺序
  （左 signal/wifi，右 battery/clock），三枚资产仍取 OH 官方件。`tools/genohstatus.py`
  取三枚光栅化件的透明度通道当覆盖率蒙版，图标行的 `opacity=0.7` 烘进覆盖率；
  运行期由前景色（纯白）着墨，落在任何壁纸上都对——不对着壁纸预合成。
- 导航符号（返回/主页/多任务/旋转）的矢量源是本仓自绘，在 `../navglyphs/`
  （屏条三键由生成器的导航键键线格生成——见那边的 README）。
- dock 常驻顺序：`PhonePresetDockItem.ts` 官方 Contacts→Photos→Settings→MMS；
  本仓第四位换项为 TERMINAL（图标是本仓原创）。
- dock 背板：PhoneSmartDock `calculateDock` 官方几何——源条 668×156、
  radius44、4 位、108px 图标，运行期 1.5× 滤波到 1002×234；背板带真透明度
  （#85FAFAFA）与抗锯齿圆角，四段拆分保留每 app 独立命中面。
- 再生成顺序：先 `python3 tools/genohicons.py` 刷新 app 图标，再
  `python3 tools/genohstatus.py` 把符号光栅化成蒙版、把这些图标嵌入 dock 分段。
