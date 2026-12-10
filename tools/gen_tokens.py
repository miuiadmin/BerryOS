#!/usr/bin/env python3
"""Design token generator and parity gate (Step 3 of Display & Design Token Foundation).

Reads `[spacing]`, `[shape]`, `[typography]`, `[motion]` from `tools/design_tokens.toml`
and emits `user/berry-ui/src/tokens.rs` (`no_std`, zero alloc, pure `const` tables).

Modes:
  --write     Regenerate user/berry-ui/src/tokens.rs from tools/design_tokens.toml.
  --check     Verify schema, byte-exact parity with user/berry-ui/src/tokens.rs,
              and enforce that the listed spacing/radius constants in
              user/berry-ui/src/{shell,paint,lib}.rs alias tokens (no bare literals).
  --selftest  Self-contained synthetic tests (zero real-repo writes).
"""

from __future__ import annotations

import argparse
import re
import sys
import tempfile
from pathlib import Path

try:
    import tomllib
except ImportError:
    print("gen_tokens: FAIL: requires Python >= 3.11 (stdlib tomllib)", file=sys.stderr)
    sys.exit(1)

ROOT = Path(__file__).resolve().parents[1]
TOML_PATH = ROOT / "tools/design_tokens.toml"
SRC_DIR = ROOT / "user/berry-ui/src"
OUT_PATH = SRC_DIR / "tokens.rs"

SPACING_ATOMS = ("xs", "sm", "md", "lg", "xl", "xxl", "xxxl", "dialog_pad", "tab_gap")
SPACING_SEMANTIC = (
    "screen_margin",
    "card_pad",
    "text_to_card",
    "group_gap",
    "item_gap",
    "bar_pad",
    "bar_gap",
    "subtitle_gap",
    "floating_margin_x",
    "floating_margin_bot",
    "fab_margin",
    "snackbar_margin",
    "dialog_pad",
    "tab_gap",
)
SHAPE_ATOMS = ("none", "xs", "sm", "md", "lg", "xl", "xxl", "xxxl", "full")
SHAPE_SEMANTIC = ("button", "card", "check", "chip", "input", "panel", "sheet", "snackbar")
TYPE_ROLES = ("display", "title", "headline", "body", "label", "caption")
FAMILIES = {"sans": "FontFamily::Sans", "serif": "FontFamily::Serif", "mono": "FontFamily::Mono"}
MOTION_KEYS = ("short_ms", "medium_ms", "long_ms")

# 常量 → 必须引令牌、不得退回裸字面量：源文件名 → [(常量名, 允许引用的令牌模块)]。
# 覆盖组件包的间距与圆角常量，以及内核里恰是间距或圆角的几个有名常量；组件的尺寸（高、最小宽）
# 与内部度量（描边厚、光标宽、阴影步长）不是间距也不是圆角，仍是代码里的有名常量。
TOKEN_ALIASES: dict[str, list[tuple[str, str]]] = {
    "shell.rs": [
        ("BAR_PAD_VP", "spacing"),
        ("BAR_GAP_VP", "spacing"),
        ("SUBTITLE_GAP_VP", "spacing"),
        ("TAB_GAP_VP", "spacing"),
        ("FLOATING_BAR_MARGIN_X_VP", "spacing"),
        ("FLOATING_BAR_MARGIN_BOT_VP", "spacing"),
        ("FAB_MARGIN_VP", "spacing"),
        ("DIALOG_PAD_VP", "spacing"),
        ("PANEL_RADIUS_VP", "shape"),
        ("SNACKBAR_MARGIN_VP", "spacing"),
    ],
    "paint.rs": [("FIELD_RADIUS", "shape"), ("CHECK_RADIUS", "shape")],
    "lib.rs": [
        ("BUTTON_PAD_X", "spacing"),
        ("CHIP_PAD_X", "spacing"),
        ("BADGE_PAD_X", "spacing"),
        ("FAB_LABEL_GAP", "spacing"),
    ],
}


class TokenError(Exception):
    pass


def _u32(val: object, name: str, lo: int = 0, hi: int = 100_000) -> int:
    if isinstance(val, bool) or not isinstance(val, int) or val < lo or val > hi:
        raise TokenError(f"{name}: expected int in [{lo}, {hi}], got {val!r}")
    return val


def _resolve_map(atoms: dict[str, int], raw_sem: dict, expected_keys: tuple[str, ...], group: str) -> dict[str, int]:
    if not isinstance(raw_sem, dict):
        raise TokenError(f"[{group}.semantic] must be a table")
    missing = [k for k in expected_keys if k not in raw_sem]
    extra = [k for k in raw_sem if k not in expected_keys]
    if missing or extra:
        raise TokenError(f"[{group}.semantic] key mismatch: missing={missing} extra={extra}")
    out: dict[str, int] = {}
    for k in expected_keys:
        v = raw_sem[k]
        if isinstance(v, str):
            if v not in atoms:
                raise TokenError(f"[{group}.semantic].{k}: unknown alias target {v!r}")
            out[k] = atoms[v]
        else:
            out[k] = _u32(v, f"[{group}.semantic].{k}")
    return out


def parse_tokens(data: dict) -> dict:
    # Spacing
    raw_sp = data.get("spacing")
    if not isinstance(raw_sp, dict):
        raise TokenError("missing [spacing] table")
    sp_atoms: dict[str, int] = {}
    for k in SPACING_ATOMS:
        if k not in raw_sp:
            raise TokenError(f"[spacing].{k} missing")
        sp_atoms[k] = _u32(raw_sp[k], f"[spacing].{k}", 0, 1024)
    sp_sem = _resolve_map(sp_atoms, raw_sp.get("semantic"), SPACING_SEMANTIC, "spacing")

    # Shape
    raw_sh = data.get("shape")
    if not isinstance(raw_sh, dict):
        raise TokenError("missing [shape] table")
    sh_atoms: dict[str, int] = {}
    for k in SHAPE_ATOMS:
        if k not in raw_sh:
            raise TokenError(f"[shape].{k} missing")
        sh_atoms[k] = _u32(raw_sh[k], f"[shape].{k}", 0, 10_000)
    sh_sem = _resolve_map(sh_atoms, raw_sh.get("semantic"), SHAPE_SEMANTIC, "shape")

    # Typography
    raw_ty = data.get("typography")
    if not isinstance(raw_ty, dict):
        raise TokenError("missing [typography] table")
    ty: dict[str, dict] = {}
    for role in TYPE_ROLES:
        entry = raw_ty.get(role)
        if not isinstance(entry, dict):
            raise TokenError(f"[typography.{role}] missing")
        sz = _u32(entry.get("size_sp"), f"[typography.{role}].size_sp", 6, 128)
        lh = _u32(entry.get("line_height_sp"), f"[typography.{role}].line_height_sp", sz, 192)
        wt = _u32(entry.get("weight"), f"[typography.{role}].weight", 100, 900)
        fam = entry.get("family")
        if fam not in FAMILIES:
            raise TokenError(f"[typography.{role}].family: unknown family {fam!r}")
        ty[role] = {"size_sp": sz, "line_height_sp": lh, "weight": wt, "family": FAMILIES[fam]}
    # Monotonic type hierarchy: display > title > headline > body > label > caption.
    sizes = [ty[r]["size_sp"] for r in TYPE_ROLES]
    if sizes != sorted(sizes, reverse=True) or len(set(sizes)) != len(sizes):
        raise TokenError(f"[typography] sizes must strictly decrease across {TYPE_ROLES}: {sizes}")

    # Motion
    raw_mo = data.get("motion")
    if not isinstance(raw_mo, dict):
        raise TokenError("missing [motion] table")
    mo: dict[str, int] = {}
    for k in MOTION_KEYS:
        if k not in raw_mo:
            raise TokenError(f"[motion].{k} missing")
        mo[k] = _u32(raw_mo[k], f"[motion].{k}", 1, 5000)
    if not (mo["short_ms"] < mo["medium_ms"] < mo["long_ms"]):
        raise TokenError(f"[motion] must satisfy short < medium < long, got {mo}")

    return {
        "spacing_atoms": sp_atoms,
        "spacing_semantic": sp_sem,
        "shape_atoms": sh_atoms,
        "shape_semantic": sh_sem,
        "typography": ty,
        "motion": mo,
    }


def render_rs(tok: dict) -> str:
    lines: list[str] = [
        "//! 由 tools/gen_tokens.py 从 tools/design_tokens.toml 生成——勿手改。",
        "//!",
        "//! BerryOS 设计令牌单源（间距、形状圆角、排印、动效；W3C DTCG 2025.10 / Material 3 /",
        "//! HarmonyOS 对齐）：零浮点、no_std、`const` 可算。间距只随密度，圆角再乘用户的圆角系数",
        "//! `radius_scale`（0..=1500 千分比），排印 em 像素 = sp × 密度 × `font_scale` / 1000。",
        "",
        "use berry_gfx::cmd::Color;",
        "use crate::desc::TextStyle;",
        "use crate::metrics::MAX_TEXT_PX;",
        "use crate::Density;",
        "",
        "/// 字体比例默认值（1000 = 100%）与合法范围（80%..=200%，含老人机大字档）。",
        "pub const FONT_SCALE_DEFAULT: u16 = 1000;",
        "pub const FONT_SCALE_MIN: u16 = 800;",
        "pub const FONT_SCALE_MAX: u16 = 2000;",
        "",
        "/// 主题圆角系数默认值（1000 = 100%）与合法范围（0 = 全直角，1500 = 150% 大圆角）。",
        "pub const RADIUS_SCALE_DEFAULT: u16 = 1000;",
        "pub const RADIUS_SCALE_MIN: u16 = 0;",
        "pub const RADIUS_SCALE_MAX: u16 = 1500;",
        "",
        "/// 间距令牌（vp/dp，随有理数密度换算成像素，不随字号或圆角系数变）。",
        "pub mod spacing {",
    ]
    for k in SPACING_ATOMS:
        lines.append(f"    pub const {k.upper()}: u32 = {tok['spacing_atoms'][k]};")
    lines.append("")
    for k in SPACING_SEMANTIC:
        if k in SPACING_ATOMS:
            continue
        lines.append(f"    pub const {k.upper()}: u32 = {tok['spacing_semantic'][k]};")
    lines += [
        "}",
        "",
        "/// 形状圆角令牌（vp/dp，乘密度后再乘用户的 `radius_scale / 1000`）。令牌决定设计形状：`full` 是胶囊，",
        "/// 落笔时取短边的一半作设计圆角（`paint::surface_radius`），由光栅核钳到短边的一半。",
        "pub mod shape {",
    ]
    for k in SHAPE_ATOMS:
        lines.append(f"    pub const {k.upper()}: u32 = {tok['shape_atoms'][k]};")
    lines.append("")
    for k in SHAPE_SEMANTIC:
        lines.append(f"    pub const {k.upper()}: u32 = {tok['shape_semantic'][k]};")
    lines += [
        "}",
        "",
        "/// 字体族（排印令牌的字体槽位，可换系统字体脸）。",
        "#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]",
        "pub enum FontFamily {",
        "    Sans,",
        "    Serif,",
        "    Mono,",
        "}",
        "",
        "/// 排印角色（六级层级：Display / Title / Headline / Body / Label / Caption）。",
        "#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]",
        "pub enum TypeRole {",
        "    Display,",
        "    Title,",
        "    Headline,",
        "    Body,",
        "    Label,",
        "    Caption,",
        "}",
        "",
        "/// 一条复合排印令牌（字号 sp、行高 sp、字重、字体族）。",
        "#[derive(Debug, Clone, Copy, PartialEq, Eq)]",
        "pub struct TypeToken {",
        "    pub size_sp: u16,",
        "    pub line_height_sp: u16,",
        "    pub weight: u16,",
        "    pub family: FontFamily,",
        "}",
        "",
        "/// 排印令牌表。",
        "pub mod typography {",
        "    use super::{FontFamily, TypeRole, TypeToken};",
        "",
    ]
    for role in TYPE_ROLES:
        t = tok["typography"][role]
        lines.append(
            f"    pub const {role.upper()}: TypeToken = TypeToken {{ "
            f"size_sp: {t['size_sp']}, line_height_sp: {t['line_height_sp']}, "
            f"weight: {t['weight']}, family: {t['family']} }};"
        )
    lines += [
        "",
        "    pub const fn for_role(role: TypeRole) -> TypeToken {",
        "        match role {",
        "            TypeRole::Display => DISPLAY,",
        "            TypeRole::Title => TITLE,",
        "            TypeRole::Headline => HEADLINE,",
        "            TypeRole::Body => BODY,",
        "            TypeRole::Label => LABEL,",
        "            TypeRole::Caption => CAPTION,",
        "        }",
        "    }",
        "}",
        "",
        "/// 动效时长令牌（毫秒）。",
        "pub mod motion {",
    ]
    for k in MOTION_KEYS:
        lines.append(f"    pub const {k.upper()}: u32 = {tok['motion'][k]};")
    lines += [
        "}",
        "",
        "/// 运行期设计比例快照：把密度、字号比例与主题圆角系数收在一处，供组件与页面按令牌换算像素。",
        "#[derive(Debug, Clone, Copy, PartialEq, Eq)]",
        "pub struct DesignScale {",
        "    pub density: Density,",
        "    /// 全局字号比例（千分比，1000 = 100%，夹在 800..=2000）。",
        "    pub font_scale: u16,",
        "    /// 全局主题圆角系数（千分比，1000 = 100%，0 = 全直角，1500 = 150% 大圆角）。",
        "    pub radius_scale: u16,",
        "}",
        "",
        "impl DesignScale {",
        "    pub const fn new(density: Density, font_scale: u16, radius_scale: u16) -> DesignScale {",
        "        let fs = if font_scale < FONT_SCALE_MIN {",
        "            FONT_SCALE_MIN",
        "        } else if font_scale > FONT_SCALE_MAX {",
        "            FONT_SCALE_MAX",
        "        } else {",
        "            font_scale",
        "        };",
        "        let rs = if radius_scale > RADIUS_SCALE_MAX { RADIUS_SCALE_MAX } else { radius_scale };",
        "        DesignScale { density: Density::new(density.num, density.den), font_scale: fs, radius_scale: rs }",
        "    }",
        "",
        "    /// 间距令牌（vp）→ 物理像素（只随密度）。",
        "    pub const fn spacing_px(self, vp: u32) -> u32 {",
        "        self.density.vp(vp)",
        "    }",
        "",
        "    /// 形状圆角令牌（vp）→ 物理像素（乘密度再乘圆角系数；`radius_scale == 0` 恒返回 0）。",
        "    pub const fn radius_px(self, vp: u32) -> u16 {",
        "        if vp == 0 || self.radius_scale == 0 {",
        "            return 0;",
        "        }",
        "        if vp >= shape::FULL {",
        "            return u16::MAX;",
        "        }",
        "        let base = self.density.vp(vp) as u64;",
        "        let scaled = (base * (self.radius_scale as u64) + 500) / 1000;",
        "        if scaled > u16::MAX as u64 { u16::MAX } else { scaled as u16 }",
        "    }",
        "",
        "    /// 把已换算到像素的基准圆角乘圆角系数（`radius_scale == 1000` 原样返回零漂移）。胶囊面的",
        "    /// 设计圆角是短边的一半，要随系数变小时传那一半（组件包的悬浮栏与搜索框如此）。",
        "    pub const fn scale_radius_px(self, base_px: u32) -> u32 {",
        "        if base_px == 0 || self.radius_scale == 0 {",
        "            return 0;",
        "        }",
        "        if self.radius_scale == RADIUS_SCALE_DEFAULT {",
        "            return base_px;",
        "        }",
        "        let scaled = (base_px as u64 * (self.radius_scale as u64) + 500) / 1000;",
        "        if scaled > u32::MAX as u64 { u32::MAX } else { scaled as u32 }",
        "    }",
        "",
        "    /// 排印角色 → 物理 em 像素高（`sp × density × font_scale / 1000`，夹在 8..=MAX_TEXT_PX）。",
        "    pub const fn text_em_px(self, role: TypeRole) -> u16 {",
        "        let sp = typography::for_role(role).size_sp as u32;",
        "        let base = self.density.vp(sp) as u64;",
        "        let scaled = (base * (self.font_scale as u64) + 500) / 1000;",
        "        if scaled < 8 {",
        "            8",
        "        } else if scaled > MAX_TEXT_PX as u64 {",
        "            MAX_TEXT_PX",
        "        } else {",
        "            scaled as u16",
        "        }",
        "    }",
        "",
        "    /// 排印角色 + 前景色 → 连续像素字号 `TextStyle`。`px_size` 是设计像素（sp × 密度，夹在",
        "    /// 8..=MAX_TEXT_PX），不乘用户的字号比例：`TextStyle::px_size` 一律是设计像素，比例由界面库",
        "    /// 在量宽与落笔时恰好乘一次。生效 em 见 [`Self::text_em_px`]。",
        "    pub const fn text_style(self, role: TypeRole, fg: Color) -> TextStyle {",
        "        let sp = typography::for_role(role).size_sp as u32;",
        "        let base = self.density.vp(sp) as u64;",
        "        let px = if base < 8 {",
        "            8",
        "        } else if base > MAX_TEXT_PX as u64 {",
        "            MAX_TEXT_PX as u64",
        "        } else {",
        "            base",
        "        };",
        "        TextStyle::px(fg, px as u16)",
        "    }",
        "}",
        "",
    ]
    return "\n".join(lines)


def check_no_bare_tokens(text: str, aliases: list[tuple[str, str]]) -> None:
    """Enforce that listed constants alias crate::tokens::<module> rather than bare numbers.

    合法形态：右值里出现 `tokens::<module>::`（直接引用或算式，如 `2 * crate::tokens::spacing::XL`），
    或组件包里经本文件顶部的 `TOKEN_*` 别名转一手（别名本身引令牌，值经 `as u16/u32` 收窄）。
    """
    for name, module in aliases:
        m = re.search(
            rf"^\s*(?:pub(?:\(crate\))?\s+)?const\s+{name}\s*:\s*(?:u8|u16|u32|i32|usize)\s*=\s*([^;]+);",
            text,
            re.M,
        )
        if not m:
            raise TokenError(f"missing expected token constant {name}")
        rhs = m.group(1).strip()
        ok = f"tokens::{module}::" in rhs or re.fullmatch(r"TOKEN_[A-Z_]+ as u(?:16|32)", rhs) is not None
        if not ok:
            raise TokenError(f"{name} uses bare literal {rhs!r} instead of tokens::{module}::")


def load_toml(path: Path) -> dict:
    with path.open("rb") as f:
        return tomllib.load(f)


def selftest() -> int:
    sample = """
[spacing]
xs = 2
sm = 4
md = 8
lg = 12
xl = 16
xxl = 24
xxxl = 32
dialog_pad = 20
tab_gap = 3

[spacing.semantic]
screen_margin = "xl"
card_pad = "xl"
text_to_card = "xl"
group_gap = "lg"
item_gap = "md"
bar_pad = "xl"
bar_gap = "md"
subtitle_gap = "sm"
floating_margin_x = "xl"
floating_margin_bot = "lg"
fab_margin = "xl"
snackbar_margin = "md"
dialog_pad = "dialog_pad"
tab_gap = "tab_gap"

[shape]
none = 0
xs = 4
sm = 8
md = 12
lg = 16
xl = 20
xxl = 28
xxxl = 32
full = 9999

[shape.semantic]
button = "full"
card = "sm"
check = 5
chip = "full"
input = "xl"
panel = "md"
sheet = "none"
snackbar = "sm"

[typography.display]
size_sp = 32
line_height_sp = 40
weight = 400
family = "sans"

[typography.title]
size_sp = 22
line_height_sp = 28
weight = 500
family = "sans"

[typography.headline]
size_sp = 17
line_height_sp = 22
weight = 500
family = "sans"

[typography.body]
size_sp = 15
line_height_sp = 20
weight = 400
family = "sans"

[typography.label]
size_sp = 13
line_height_sp = 18
weight = 500
family = "sans"

[typography.caption]
size_sp = 11
line_height_sp = 16
weight = 400
family = "sans"

[motion]
short_ms = 120
medium_ms = 240
long_ms = 400
"""
    # 1. Valid parse + deterministic render.
    parsed = parse_tokens(tomllib.loads(sample))
    rs = render_rs(parsed)
    assert "pub const SCREEN_MARGIN: u32 = 16;" in rs
    assert "pub const PANEL: u32 = 12;" in rs
    assert "pub const CARD: u32 = 8;" in rs, "semantic aliases resolve to their atom's value"
    assert "pub const BUTTON: u32 = 9999;" in rs, "a full alias carries FULL"
    assert "pub const BODY: TypeToken = TypeToken { size_sp: 15" in rs
    assert "pub const SHORT_MS: u32 = 120;" in rs
    assert render_rs(parsed) == rs

    # 2. Rejects: unknown alias, non-monotonic typography, bad family, bad motion order.
    def expect_err(mutated: str, needle: str) -> None:
        try:
            parse_tokens(tomllib.loads(mutated))
        except TokenError as e:
            assert needle in str(e), f"expected {needle!r}, got {e}"
            return
        raise AssertionError(f"expected TokenError({needle!r})")

    expect_err(sample.replace('screen_margin = "xl"', 'screen_margin = "bogus"'), "unknown alias")
    expect_err(sample.replace("size_sp = 22", "size_sp = 32"), "line_height_sp")
    expect_err(
        sample.replace("size_sp = 22\nline_height_sp = 28", "size_sp = 32\nline_height_sp = 40"),
        "strictly decrease",
    )
    expect_err(sample.replace('family = "sans"', 'family = "comic"', 1), "unknown family")
    expect_err(sample.replace("short_ms = 120", "short_ms = 300"), "short < medium < long")

    # 3. Bare-literal gate: positive & negative legs for every aliased constant, in both `pub` and
    #    `pub(crate)` forms (the latter with an arithmetic right-hand side).
    for filename, aliases in TOKEN_ALIASES.items():
        lines = [f"pub const {name}: u32 = crate::tokens::{module}::X;" for name, module in aliases]
        check_no_bare_tokens("\n".join(lines), aliases)
        check_no_bare_tokens(
            "pub(crate) const FIELD_RADIUS: i32 = crate::tokens::shape::INPUT as i32;\n"
            "pub(crate) const BUTTON_PAD_X: u32 = 2 * crate::tokens::spacing::XL;",
            [("FIELD_RADIUS", "shape"), ("BUTTON_PAD_X", "spacing")],
        )
        # Poison one constant at a time: only that constant's line changes, and the failure names it.
        for i, (name, module) in enumerate(aliases):
            assert f"crate::tokens::{module}::X" in lines[i]
            poisoned = list(lines)
            poisoned[i] = f"pub const {name}: u32 = 16;"
            try:
                check_no_bare_tokens("\n".join(poisoned), aliases)
            except TokenError as e:
                assert name in str(e) and "bare literal" in str(e), (filename, name, str(e))
            else:
                raise AssertionError(f"bare literal for {name} in {filename} must fail")
        try:
            check_no_bare_tokens("pub const OTHER: u32 = 1;", aliases)
        except TokenError as e:
            assert "missing expected token constant" in str(e)
        else:
            raise AssertionError("a missing aliased constant must fail")
    # A constant that names the wrong token module is still bare (a radius must not cite spacing).
    try:
        check_no_bare_tokens("pub const PANEL_RADIUS_VP: u32 = crate::tokens::spacing::MD;", [("PANEL_RADIUS_VP", "shape")])
    except TokenError as e:
        assert "bare literal" in str(e)
    else:
        raise AssertionError("a radius citing a spacing token must fail")
    # The shell.rs alias form: `TOKEN_X as u16` is accepted because the alias itself cites a token.
    check_no_bare_tokens("pub const FAB_MARGIN_VP: u16 = TOKEN_FAB_MARGIN as u16;", [("FAB_MARGIN_VP", "spacing")])

    # 4. File write/read roundtrip in temp dir.
    with tempfile.TemporaryDirectory() as td:
        p = Path(td) / "tokens.rs"
        p.write_text(rs, encoding="utf-8")
        assert p.read_text(encoding="utf-8") == rs

    print("gen_tokens selftest: 4 legs PASS (parse+emit / schema rejects / bare-literal gate per aliased constant / roundtrip)")
    return 0


def main() -> int:
    ap = argparse.ArgumentParser()
    g = ap.add_mutually_exclusive_group(required=True)
    g.add_argument("--write", action="store_true")
    g.add_argument("--check", action="store_true")
    g.add_argument("--selftest", action="store_true")
    args = ap.parse_args()

    if args.selftest:
        return selftest()

    try:
        tok = parse_tokens(load_toml(TOML_PATH))
        expected = render_rs(tok)
        if args.write:
            OUT_PATH.write_text(expected, encoding="utf-8")
            print(f"gen_tokens: wrote {OUT_PATH.relative_to(ROOT)} ({len(expected)} bytes)")
            return 0
        # --check
        if not OUT_PATH.exists():
            raise TokenError(f"{OUT_PATH.relative_to(ROOT)} missing; run tools/gen_tokens.py --write")
        actual = OUT_PATH.read_text(encoding="utf-8")
        if actual != expected:
            raise TokenError(f"{OUT_PATH.relative_to(ROOT)} drifted from {TOML_PATH.relative_to(ROOT)}; run tools/gen_tokens.py --write")
        for filename, aliases in TOKEN_ALIASES.items():
            path = SRC_DIR / filename
            if path.exists():
                try:
                    check_no_bare_tokens(path.read_text(encoding="utf-8"), aliases)
                except TokenError as e:
                    raise TokenError(f"{filename}: {e}") from None
        print(
            "gen_tokens: PASS (design_tokens.toml == berry-ui/src/tokens.rs; "
            f"{sum(len(v) for v in TOKEN_ALIASES.values())} spacing/radius constants alias tokens, zero bare literals)"
        )
        return 0
    except TokenError as e:
        print(f"gen_tokens: FAIL: {e}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
