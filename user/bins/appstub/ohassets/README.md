# OpenHarmony 视觉资产源（Apache-2.0）

本目录只放原始视觉资产/源，供 `tools/genohicons.py` 生成 appstub 图标；
产物在构建取用的那一处：有 crate 资产目录的应用在 `user/bins/<crate>/icons/icon.png`（files、photos、camera、messages、browser、berry-term），CONTACTS 与 SETTINGS 在本目录的 `apps/<ID>/icons/icon.png`；TERMINAL——它的图标是本仓原创（见下节），产物单源在 `user/bins/berry-term/icons/icon.png`，本目录与 `apps/` 下都没有它的任何文件。

图标有两条生成路（`tools/genohicons.py`）：
- **整图直接用**（`EXACT_ICONS`，四枚）：官方 AppScope 图标本身就是「色底 + 符号」的成砖形，缩到 108 后量化入册——Settings、Photos、Camera、Contacts。
- **OH 符号压本仓渐变砖**（其余）：外轮廓取 `icon_mask.png`，符号取 OH 源光栅化的白 alpha 形（`glyphs/`）或官方整图的 alpha（见「官方整图当符号形」节），色底是本仓配色——Browser、Files、Messages、Terminal（符号为原创）。

| 资产 | OpenHarmony 源仓 / commit | 源路径 |
|---|---|---|
| icon_mask.png | `openharmony/global_system_resources` @ `6b8decf6f1096706940242fd6784248b9c503c99` | `systemres/main/resources/base/media/ohos_icon_mask.png` |
| settings.svg | `openharmony/applications_settings` @ `aac607310ec30e30d1d54db2e04d055655f72730` | `product/phone/src/main/resources/base/media/ic_public_settings.svg` |
| files.png | `openharmony/applications_filepicker` @ `5438caec93de79e5c7395887771d2e7a304bd861` | `AppScope/resources/base/media/app_icon.png` |
| photos.svg | `openharmony/global_system_resources` @ `6b8decf6f1096706940242fd6784248b9c503c99` | `systemres/main/resources/base/media/ohos_ic_public_albums.svg` |
| camera.svg | 同 global_system_resources | `systemres/main/resources/base/media/ohos_ic_public_camera.svg` |
| contacts.svg | `openharmony/applications_contacts` @ `6be5a44abb3e672355214d4fcf7fd00d8adce723` | `entry/src/main/resources/base/media/ic_public_contacts.svg` |
| messages.svg | 同 applications_contacts | `entry/src/main/resources/base/media/ic_public_message.svg` |
| browser.svg | 同 global_system_resources | `systemres/main/resources/base/media/ohos_ic_public_web.svg` |
| mms_app.png（2026-12-02 起退役，生成器不再读） | `openharmony/applications_mms` @ `79298c9da3914247e47038f3fa790c7de22172be` | `AppScope/resources/base/media/app_icon.png` |

官方 AppScope 整图（`settings_app`/`photos_app`/`camera_app`/`contacts_app`/`mms_app`）的逐件 commit 与 SHA-256 另登在 `docs/第三方资产清单-v1.1.md` §2。

这些仓库均为 Apache-2.0。此处仅使用独立视觉资产，不复制业务代码；
渐变色底为本仓生成，glyph/外轮廓来自上表资产。

## 官方整图当符号形（2026-12-02 起，Files）

有些 OH 官方 AppScope 图标本身就是「透明底 + 单色符号」——没有色底、没有渐变——它的 alpha 通道就是符号形。
`tools/genohicons.py` 的 `glyph_from_official_alpha` 取这种整图的 alpha、填成白色，走与 `glyphs/` 同一条「砖上压白符号」的路径（表 `OFFICIAL_ALPHA_GLYPHS`）。

| 图标 | 取形源 | 做法 | 色底（本仓） |
|---|---|---|---|
| Files | `raw/files.png`（filepicker `app_icon.png`，96×96 透明底黑线框文件夹，笔画芯 alpha=230） | 取 alpha 当符号形填白，形状零改动、不另画一笔；笔画芯 alpha 230→255 线性归一（230 是黑线画在白底上的设计值，本套其余白符号笔画芯都是 255——白线压色底若按 230 会透出一层砖色成奶白，与其余图标不是一套）。 | (255,159,46)→(255,106,0) 橙渐变 |

`glyphs/files.png` 是早先备下的同形白形（RGB 已翻白、alpha 未归一仍 230），生成器不读它（FILES 此前走整图、现在取 `raw/files.png` 的 alpha）。

## 不再直接用官方 AppScope 图标的两枚（2026-12-02 起）

- **MMS（Messages）**：此前直接用 `applications_mms` 的 `app_icon.png`（上表 `mms_app.png`）——蓝底上罩一层方格底纹加四个白瓣，与其余图标「砖 + 符号」不是一套。方格纹在源图里（第 10 行底色 R=62/G=151，每隔约 13–15 列冒出一列略亮的 R 71–79/G 155–158），不是打包或解码造成的。改走通用路径：符号取 `messages.svg`（`ic_public_message.svg`，contacts 仓）光栅化的白气泡 `glyphs/messages.png`，压本仓蓝渐变 (77,141,255)→(0,82,217)。`raw/mms_app.png` 留在仓里只作记录，生成器不再读它。
- **Files**：此前直接用 filepicker 的 `app_icon.png`——透明底黑线框文件夹，没有砖，与其余不是一套。改走「官方整图当符号形」（上节）。

两枚改路前后的像素哈希与自检账面钉在 `tools/genohicons.py` 的 `GOLDEN_PX_SHA256`/`EDGE_COUNTS`/`INK_SUMS`/`ANCHORS` 四张表。

## 原创资产（BerryOS 自有，不记到 OpenHarmony 名下）

| 图标 | 产物位 | 来源 |
|---|---|---|
| 终端（TERMINAL，白色圆角终端窗——顶部一条标题栏缝、窗腹一枚镂空的 `>_` 提示符——压在深灰蓝渐变圆角砖上，108×108） | `user/bins/berry-term/icons/icon.png` | 本仓原创：窗形与提示符由 `tools/genohicons.py` 的 `prompt_glyph` 程序化自绘（2026-11-29 起的形，此前是单独一枚白色 `>_`），渐变底色值自造；外轮廓复用上表 `icon_mask.png`（Apache-2.0，已列）。OpenHarmony 没有终端应用，无官方资产可引；不抄任何外部字体、图标库或别的系统的资产。 |
