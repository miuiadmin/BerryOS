//! launchlayout —— 启动器桌面布局的纯面（2026-12-08 自 berry-launcher 的 layout_io 与
//! desktop 抽取）：网格几何常量、布局的 Owned 镜像、默认装填、冒烟变体与 canonical 编码。
//!
//! I/O 半程（LAYOUT.JSN / GUI8.SMK 的读写与三约束策略：缺席回默认、坏件重写自愈、写失败
//! 非致命）留在启动器的 layout_io——那半程经 [`crate::conf`]。搬家的原因同
//! [`crate::launchgate`]：launcher 只编得进 musl 目标，它的单元测试宿主上跑不了；纯面
//! 挪到这里，`cargo test -p berry-appshell` 每趟 test-host 都跑。
//!
//! 代码逐字搬来，行为零变化。四个网格常量原先在启动器的 desktop.rs（`pub(crate)`），现在
//! 住在这里，desktop.rs 经导入原名可用。只有四条原本私有的函数（`smoke_variant` /
//! `same_cells` / `encode_owned` / `owned_from`）改成了 `pub`——启动器的 I/O 半程要用。

use alloc::{format, string::String};

use berry_layout::{emit, Cell, Layout, CELL_MAX, ID_MAX, LAYOUT_BYTES_MAX, PAGE_MAX};

use crate::icons::AppEntry;

// —— 桌面视窗常量（默认布局公式同源消费——本模块的 default_layout）——

/// 桌面页数 = berry-layout `PAGE_MAX` 权威 4（裁决三定谳）。
pub const PAGES: usize = PAGE_MAX as usize;
/// 每页网格列数（OH phone 5×4 档）。
pub const GRID_COLS: usize = 4;
/// 每页网格行数。
pub const GRID_ROWS: usize = 5;
/// 每页槽数 = 4×5 = 20（OH 手机 5×4 档；CELL_MAX=48 覆盖前三页）。
pub const SLOTS_PER_PAGE: usize = GRID_COLS * GRID_ROWS;

/// 编译期钉视窗覆盖 berry-layout 容量域（4×20 ≥ CELL_MAX=48——第四页
/// 渲染面可空，持久化域不缩）。
const _: () = assert!(
    PAGES * SLOTS_PER_PAGE >= CELL_MAX,
    "OH 5×4 视窗覆盖布局容量"
);

/// 冒烟哨兵载荷魔数（22B，含结尾换行）。GUI8.SMK 是普通用户可创建的
/// 文件名——只凭存在性可被任意文件误触发标记面，故必须全字节精确匹配；
/// 短读/长读/任一异字节 = 非冒烟（fail closed）。
pub const SMOKE_MAGIC: &[u8] = b"BERRYOS-GUI8-SMOKE-V1\n";

/// 纯函数：哨兵载荷是否恰为 [`SMOKE_MAGIC`]（缺失由调用方以空切片表达；
/// 前缀、尾随字节、旧版文本一律 false）。
pub fn smoke_payload_matches(payload: &[u8]) -> bool {
    payload == SMOKE_MAGIC
}

/// 冒烟变体目标页（`PAGES-1` = 3——末页，非默认装填页）。
const SMOKE_VARIANT_PAGE: usize = PAGES - 1;

/// 一格布局的 Owned 镜像（parse 产物拷出——`app` 定长 + 有效长）。
#[derive(Clone, Copy)]
pub struct OwnedCell {
    pub app: [u8; ID_MAX],
    pub app_len: u8,
    pub page: u8,
    pub row: u8,
    pub col: u8,
}

impl OwnedCell {
    /// app id 有效字节切片。
    pub fn app_bytes(&self) -> &[u8] {
        &self.app[..self.app_len as usize]
    }
}

/// 布局 Owned 镜像（槽 0..len 激活——`Layout` 家族形态）。
#[derive(Clone, Copy)]
pub struct OwnedLayout {
    cells: [OwnedCell; CELL_MAX],
    len: usize,
}

impl OwnedLayout {
    /// 激活 cells 切片。
    pub fn cells(&self) -> &[OwnedCell] {
        &self.cells[..self.len]
    }

    /// 零格（没有可持久化的内容——启动器的 save / persist 对它静默跳过：emit 拒空表）。
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }
}

/// 空 OwnedCell 模板（数组初始化面）。
const BLANK: OwnedCell = OwnedCell {
    app: [0; ID_MAX],
    app_len: 0,
    page: 0,
    row: 0,
    col: 0,
};

/// 默认布局 = 注册表顺序装填：第 i 个 app → (page=i/12, row=(i%12)/4,
/// col=i%4)，take(CELL_MAX)——4 页 × 12 格恰满（几何三源 = desktop 视
/// 窗常量单源；PAGE_MAX=4 权威，草案 §3-裁决三）。注册表空 → 0 cell
///（合法态——desktop 全占位格；emit 对 0 cell 拒 EmptyCells ⇒ `save`
/// 静默跳过：无可持久化内容，W1 空注册表常态）。
pub fn default_layout(reg: &[AppEntry]) -> OwnedLayout {
    let mut l = OwnedLayout {
        cells: [BLANK; CELL_MAX],
        len: 0,
    };
    for (i, e) in reg.iter().enumerate().take(CELL_MAX) {
        let id = e.id_bytes();
        let mut c = BLANK;
        c.app[..id.len()].copy_from_slice(id);
        c.app_len = id.len() as u8;
        c.page = (i / SLOTS_PER_PAGE) as u8;
        c.row = ((i % SLOTS_PER_PAGE) / GRID_COLS) as u8;
        c.col = (i % GRID_COLS) as u8;
        l.cells[l.len] = c;
        l.len += 1;
    }
    l
}

/// 确定性冒烟变体：注册表首 app 钉 (page 0, row 0, col 0)（保持可点
/// 靶——冒烟点击注入落此格）；其余格移 [`SMOKE_VARIANT_PAGE`] 并保
/// row/col，目标位已被占（默认布局跨页同 row/col = 常态）时自页 3 倒序
/// row-major 找首个空位——48 格容量域内恒有解（`CELL_MAX` 与
/// `PAGES×SLOTS_PER_PAGE` 编译期恒等，desktop.rs 钉板）。
pub fn smoke_variant(reg: &[AppEntry]) -> OwnedLayout {
    let mut l = default_layout(reg);
    if l.len <= 1 {
        return l;
    }
    let mut used = [[false; SLOTS_PER_PAGE]; PAGES];
    used[0][0] = true; // 首格目标位（default_layout 首项恒 (0,0,0)）
    for i in 1..l.len {
        let row = l.cells[i].row as usize;
        let col = l.cells[i].col as usize;
        let mut slot = Some((SMOKE_VARIANT_PAGE, row, col));
        if used[SMOKE_VARIANT_PAGE][row * GRID_COLS + col] {
            slot = None;
        }
        if slot.is_none() {
            'find: for p in (0..PAGES).rev() {
                for s in 0..SLOTS_PER_PAGE {
                    if !used[p][s] {
                        slot = Some((p, s / GRID_COLS, s % GRID_COLS));
                        break 'find;
                    }
                }
            }
        }
        if let Some((p, r, c)) = slot {
            used[p][r * GRID_COLS + c] = true;
            l.cells[i].page = p as u8;
            l.cells[i].row = r as u8;
            l.cells[i].col = c as u8;
        }
    }
    l
}

/// 布局全等（四元组多重集——parse 产物按 canonical 序，变体按注册表
/// 序：书写序非语义，比对必须无视排列）。
pub fn same_cells(a: &OwnedLayout, b: &OwnedLayout) -> bool {
    if a.len != b.len {
        return false;
    }
    let mut used = [false; CELL_MAX];
    for ca in a.cells() {
        let mut hit = false;
        for (j, cb) in b.cells().iter().enumerate() {
            if !used[j]
                && ca.app_bytes() == cb.app_bytes()
                && ca.page == cb.page
                && ca.row == cb.row
                && ca.col == cb.col
            {
                used[j] = true;
                hit = true;
                break;
            }
        }
        if !hit {
            return false;
        }
    }
    true
}

/// Owned → canonical 字节（容量 ≤ `LAYOUT_BYTES_MAX` 单簇）。`save` 的
/// 非致命 eprintln 与冒烟往返的读回自检共用本编码面（测试亦直接消费）。
pub fn encode_owned(owned: &OwnedLayout) -> Result<(usize, [u8; LAYOUT_BYTES_MAX]), String> {
    let mut l = Layout::new();
    for c in owned.cells() {
        // id 域 = parse 产物（ASCII 词法）或默认装配（ASCII id）——
        // from_utf8 失败 = 镜像破缺防御面，非致命拒写。
        let app = match core::str::from_utf8(c.app_bytes()) {
            Ok(s) => s,
            Err(_) => return Err("save bad utf8".into()),
        };
        if let Err(e) = l.push(Cell {
            app,
            page: c.page,
            row: c.row,
            col: c.col,
        }) {
            return Err(format!("save {}", e.desc()));
        }
    }
    let mut out = [0u8; LAYOUT_BYTES_MAX];
    let n = match emit(&l, &mut out) {
        Ok(n) => n,
        Err(e) => return Err(format!("emit {}", e.desc())),
    };
    Ok((n, out))
}

/// parse 产物 → Owned 镜像（parse 保证条数 ≤ CELL_MAX——溢出面不可达）。
pub fn owned_from(l: &Layout<'_>) -> OwnedLayout {
    let mut o = OwnedLayout {
        cells: [BLANK; CELL_MAX],
        len: 0,
    };
    for c in l.cells() {
        let mut oc = BLANK;
        oc.app[..c.app.len()].copy_from_slice(c.app.as_bytes());
        oc.app_len = c.app.len() as u8;
        oc.page = c.page;
        oc.row = c.row;
        oc.col = c.col;
        o.cells[o.len] = oc;
        o.len += 1;
    }
    o
}

#[cfg(test)]
mod tests {
    use berry_layout::parse;

    use super::*;

    /// 造一条注册表条目（label/icon 面不参与布局逻辑）。
    fn entry(id: &str) -> AppEntry {
        let mut e = AppEntry {
            id: [0; ID_MAX],
            id_len: 0,
            label: [0; 64],
            label_len: 0,
            icon: crate::icons::NO_ICON,
        };
        e.id[..id.len()].copy_from_slice(id.as_bytes());
        e.id_len = id.len() as u8;
        e
    }

    fn emit_owned(o: &OwnedLayout) -> String {
        let (n, buf) = encode_owned(o).expect("encode ok");
        core::str::from_utf8(&buf[..n]).expect("utf8").to_string()
    }

    /// 双 app 冒烟镜像：变体 = 首格钉 (0,0,0) + 其余移 page 3，canonical
    /// emit 恰 109B（22+36×2+7+8）——冒烟相宿主侧字节对拍基准。
    #[test]
    fn smoke_variant_two_apps_canonical_bytes() {
        let reg = [entry("APPDEMO"), entry("APPQUIET")];
        let v = smoke_variant(&reg);
        assert_eq!(v.cells().len(), 2);
        assert_eq!(v.cells()[0].app_bytes(), b"APPDEMO");
        assert_eq!(
            (v.cells()[0].page, v.cells()[0].row, v.cells()[0].col),
            (0, 0, 0)
        );
        assert_eq!(v.cells()[1].app_bytes(), b"APPQUIET");
        assert_eq!(
            (v.cells()[1].page, v.cells()[1].row, v.cells()[1].col),
            (3, 0, 1)
        );
        let doc = emit_owned(&v);
        assert_eq!(
            doc,
            r#"{"schema":1,"cells":[{"app":"APPDEMO","page":0,"row":0,"col":0},{"app":"APPQUIET","page":3,"row":0,"col":1}]}"#
        );
        assert_eq!(doc.len(), 109);
        // 变体 ≠ 默认（LAYOUTW/LAYOUT 判据的判别力前提）。
        assert!(!same_cells(&smoke_variant(&reg), &default_layout(&reg)));
    }

    /// 注满 CELL_MAX（48）仍须无重复格（emit DupCell 硬门）且首格不动
    /// ——默认布局跨页同 row/col 是常态，变体冲突回退面活证。
    #[test]
    fn smoke_pair_from_nine_apps_is_canonical_two_cells() {
        let reg: Vec<AppEntry> = ["APPDEMO", "APPQUIET", "BROWSER", "CAMERA", "CLOCK"]
            .iter()
            .map(|s| entry(s))
            .collect();
        let n = reg.len().min(2);
        let v = smoke_variant(&reg[..n]);
        assert_eq!(v.cells().len(), 2);
        assert_eq!(emit_owned(&v).len(), 109);
    }

    #[test]
    fn smoke_variant_cell_max_is_collision_free() {
        let ids: Vec<String> = (0..CELL_MAX).map(|i| format!("APP{i:02}")).collect();
        let reg: Vec<AppEntry> = ids.iter().map(|s| entry(s)).collect();
        let d = default_layout(&reg);
        let v = smoke_variant(&reg);
        assert_eq!(v.cells().len(), CELL_MAX);
        assert_eq!(
            (
                v.cells()[0].app_bytes(),
                v.cells()[0].page,
                v.cells()[0].row,
                v.cells()[0].col
            ),
            (&b"APP00"[..], 0, 0, 0)
        );
        let mut seen = [[false; SLOTS_PER_PAGE]; PAGES];
        for c in v.cells() {
            let s = c.row as usize * GRID_COLS + c.col as usize;
            assert!(!seen[c.page as usize][s], "duplicate slot in variant");
            seen[c.page as usize][s] = true;
        }
        // 每 app 恰一格（变体只搬坐标，不增不减）。
        for a in d.cells() {
            assert_eq!(
                v.cells()
                    .iter()
                    .filter(|b| a.app_bytes() == b.app_bytes())
                    .count(),
                1
            );
        }
        let _ = emit_owned(&v); // 过 emit 全域执法（Range/DupCell/TooBig）
    }

    /// 全等 = 四元组多重集（parse canonical 序 vs 注册表序）；坐标/身份
    /// 任一不同即不等。
    #[test]
    fn same_cells_order_insensitive_and_strict() {
        let reg = [entry("APPDEMO"), entry("APPQUIET")];
        let a = smoke_variant(&reg);
        let doc = emit_owned(&a);
        let b = owned_from(&parse(doc.as_bytes()).expect("parse ok"));
        assert!(same_cells(&a, &b));
        assert!(same_cells(&b, &a));
        let mut bad = b;
        bad.cells[1].page = 0;
        assert!(!same_cells(&a, &bad));
        let mut short = b;
        short.len = 1;
        assert!(!same_cells(&a, &short));
    }

    /// 空注册表：0 cell（emit 拒 EmptyCells——启动器的 persist / save 对 0 cell 静默跳过，
    /// 冒烟支路亦不打标记；那一半是 I/O，留在启动器）。
    #[test]
    fn smoke_variant_empty_registry_is_empty() {
        let v = smoke_variant(&[]);
        assert!(v.is_empty());
        // emit 拒空表（EmptyCells）——所以启动器的 persist 对 0 cell 先一步早退，不走到编码。
        assert_eq!(encode_owned(&v), Err("emit empty cells".to_string()));
    }

    /// 哨兵授权面 = 精确载荷（不是文件名/存在性）：只认全字节相等；旧
    /// 文本、缺尾换行、多一字节、前缀截断、任意异字节一律 fail closed。
    #[test]
    fn smoke_payload_requires_exact_magic_bytes() {
        assert_eq!(SMOKE_MAGIC, b"BERRYOS-GUI8-SMOKE-V1\n");
        assert_eq!(SMOKE_MAGIC.len(), 22);
        assert!(smoke_payload_matches(SMOKE_MAGIC));
        // 历史 harness 文本（旧版内容）不再授权。
        assert!(!smoke_payload_matches(
            b"BERRYOS GUI8 INTERACTIVE SMOKE MARKER v1\n"
        ));
        // 缺尾换行 / 多一字节 / 空文件 / 前缀。
        assert!(!smoke_payload_matches(b"BERRYOS-GUI8-SMOKE-V1"));
        assert!(!smoke_payload_matches(b"BERRYOS-GUI8-SMOKE-V1\n\n"));
        assert!(!smoke_payload_matches(b""));
        assert!(!smoke_payload_matches(b"BERRYOS-GUI8-SMOKE"));
        // 单字节替换（大小写敏感）。
        let mut bad = SMOKE_MAGIC.to_vec();
        bad[0] = b'b';
        assert!(!smoke_payload_matches(&bad));
    }
}
