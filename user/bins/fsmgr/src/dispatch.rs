//! dispatch.rs —— 服务循环里不碰通道的分派面：根 overlay 全景的 READDIR 分页与项数
//! （RAM 根在前、FAT 未影子名续后、未落盘的暂存名尾接——与 LIST 同源同序）。
//!
//! 2026-12-08 从 main.rs 原样挪出来：这几个函数只吃 `Tree` / `Option<Fat>` 与协议缓冲，
//! 不依赖 berry-libc。留在 main.rs 里的话宿主挂具编不进来——`user/bins/fsmgr/host` 经
//! `#[path]` 把本文件与 `fat.rs` 一起编入，在宿主上测 overlay 的三面（LIST / READDIR /
//! STAT 根 size）同源同序。挪动前后行为逐字相同；通道收发、句柄开关、等待仍在 main.rs。

use berry_fsproto::{encode_reply_dir, encode_reply_status, DirPage, ST_BAD};
use berry_fstree::{ReadDirRes, Tree};

use crate::fat::{Fat, FatList};
use crate::trap;

/// READDIR 分页应答（协议头 READDIR 条；2026-11-29 分页刀）。根（空路径，
/// C-1 刀 4/5）= overlay 全景：RAM 根全列 + FAT 未影子名续列 + 未落盘的
/// staging 名（与 LIST 同源同序）——bsh 裸 `ls` 列 cwd 时 wire 即空，根列名
/// 的活路径只有这种空 READDIR。其余路径 = RAM 树（子名 NUL 连接 → 分页）；
/// RAM 未命中回落 FAT 目录（刀 3：FAT 卷挂 / 的子目录读面；RAM 同名项在
/// 树上时不并合——overlay 上层遮下层）。fstree resolve 把空段当名查 → 根
/// 恒 Noent，故根并合在分派层执法。返回应答长；服务端不变量违例（页编
/// 不出去）= trap（不静默）。
#[allow(clippy::too_many_arguments)]
pub fn readdir_reply(
    tree: &Tree,
    fat: &mut Option<Fat>,
    rep: &mut [u8; 256],
    txid: u32,
    name: &[u8],
    fat_name: &[u8],
    start: usize,
    page_names: &mut [u8],
    page_ty: &mut [u8],
) -> usize {
    let mut page = DirPage::new(page_names, page_ty);
    let more = if name.is_empty() {
        // RAM 段在前、FAT 段续后：RAM 段没在本页列尽就不碰 FAT；列尽了
        // FAT 段自第 (start − RAM 项数) 项续（saturating：start 落在 RAM
        // 段内时本页已装到 RAM 段尾，FAT 段从 0 起）。
        let (_, ram_more) = tree.list_root_page(&mut page, start);
        if ram_more {
            return page_out(rep, txid, &page, true);
        }
        let names = tree.root_names();
        match fat.as_ref() {
            Some(f) => f.append_names_page(&names, &mut page, start.saturating_sub(tree.root_len())),
            None => false,
        }
    } else {
        match tree.readdir_page(name, &mut page, start) {
            ReadDirRes::Page { more } => more,
            ReadDirRes::NotDir => return err_out(rep, txid, ST_BAD),
            ReadDirRes::Noent => {
                match fat.as_mut().map(|f| f.readdir_page(fat_name, &mut page, start)) {
                Some(FatList::Names(more)) => more,
                Some(FatList::NotDir) | Some(FatList::Bad) => return err_out(rep, txid, ST_BAD),
                Some(FatList::Noent) | None => return err_out(rep, txid, berry_fsproto::ST_NOENT),
                }
            }
        }
    };
    page_out(rep, txid, &page, more)
}

/// 一页编成 READDIR 成功应答（编不出去 = 服务端 bug → trap）。
fn page_out(rep: &mut [u8; 256], txid: u32, page: &DirPage, more: bool) -> usize {
    encode_reply_dir(rep, txid, page.names(), page.types(), more).unwrap_or_else(|| trap())
}

/// 5 字节错误应答（st + 回显 txid）。
fn err_out(rep: &mut [u8; 256], txid: u32, st: u8) -> usize {
    encode_reply_status(rep, txid, st).unwrap_or_else(|| trap())
}

/// 根 overlay 全景的项数（STAT 根 size 口径 = 子项数）：RAM 根项数 + FAT
/// 份（未影子的根目录项 + staging 尾项）——与 READDIR 根分页同源同序，
/// 两应答面不各自演化。
pub fn root_overlay_count(tree: &Tree, fat: Option<&Fat>) -> u32 {
    let fat_n = fat.map_or(0, |f| f.count_root_names(&tree.root_names()));
    (tree.root_len() + fat_n) as u32
}
