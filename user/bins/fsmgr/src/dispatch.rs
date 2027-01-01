//! 根目录视图。宿主挂具与服务循环共用这份分派逻辑，不依赖通道或 berry-libc。

use berry_fatfs::name_to_fat11;
use berry_fsproto::{
    encode_reply_dir, encode_reply_list, encode_reply_stat, encode_reply_status, sandbox_app_id_valid, DirPage, Req,
    LIST_MAX, ST_BAD, ST_NOENT, TYPE_DIR,
};
use berry_fstree::{ReadDirRes, StatRes, Tree};

use crate::fat::{Fat, FatList};
use crate::trap;

// Reserved-domain identity is a FAT11 key, not a spelling table.  `SBX` and
// `SBX.` therefore share one shield while `SBX.TXT` remains a legal public
// file.  Keeping the key in 11-byte form also makes the check agree with the
// FAT write/read path instead of creating a second alias vocabulary.
const RESERVED_FAT11: [u8; 11] = *b"SBX        ";
// Root overlay names are rendered as either canonical empty-extension spelling
// (`SBX`) or its wire alias (`SBX.`); keep both shadow entries. Alias
// recognition for requests remains keyed by `RESERVED_FAT11` above.
const RESERVED: &[&[u8]] = &[b"SBX", b"SBX."];

fn first_segment(path: &[u8]) -> &[u8] {
    path.split(|&b| b == 0).next().unwrap_or_default()
}

pub fn public_reserved(path: &[u8]) -> bool {
    name_to_fat11(first_segment(path)).is_some_and(|key| key == RESERVED_FAT11)
}

/// Return the owner segment of a physical `SBX/<owner>/...` path.  The caller
/// uses this only for the RPC write boundary; ordinary SDK paths are rewritten
/// to this form before the FAT layer sees them.
pub fn reserved_owner(path: &[u8]) -> Option<&[u8]> {
    public_reserved(path).then(|| path.split(|&b| b == 0).nth(1).unwrap_or_default())
}

/// A private endpoint may never write another domain's physical FAT tree.
/// FAT aliases apply to the reserved *prefix*, never to the owner identity.
/// Compare validated application ids byte-for-byte, including RAM-only ids.
pub fn cross_domain_write(path: &[u8], sender_domain: &[u8]) -> bool {
    let Some(owner) = reserved_owner(path) else {
        return false;
    };
    owner != sender_domain || !sandbox_app_id_valid(owner)
}

/// Convert a server-rewritten private path to its persistent counterpart.
/// Never project an invalid owner onto FAT, even on read or enumeration.
/// The shared volatile TMP root has no persistent projection.
pub fn fat_scoped<'a>(scoped: &[u8], out: &'a mut [u8]) -> Option<&'a [u8]> {
    let rest = scoped.strip_prefix(b"DATA\0")?;
    if !sandbox_app_id_valid(first_segment(rest)) {
        return None;
    }
    let dst = out.get_mut(..4 + rest.len())?;
    dst[..4].copy_from_slice(b"SBX\0");
    dst[4..].copy_from_slice(rest);
    Some(dst)
}

/// 根由接收端点指定，而不是从请求路径推断。私有根的两个目录都是服务端重写结果。
pub enum Root<'a> {
    Public(Option<&'a Fat>),
    Private {
        ram: &'a [u8],
        volume: &'a [u8],
        fat: Option<&'a mut Fat>,
    },
}

enum Output<'a> {
    List(&'a mut [u8], usize),
    Page(DirPage<'a>),
    Count(u32),
}

impl Output<'_> {
    /// false = 第一项装不下，停止；不跳过它去塞后面更短的名字。
    fn push(&mut self, name: &[u8], ty: u8) -> bool {
        match self {
            Self::List(buf, len) => {
                let begin = *len + usize::from(*len > 0);
                let end = begin + name.len();
                if end > buf.len() {
                    return false;
                }
                if *len > 0 {
                    buf[*len] = b' ';
                }
                buf[begin..end].copy_from_slice(name);
                *len = end;
            }
            Self::Page(page) => return page.push(name, ty),
            Self::Count(n) => *n += 1,
        }
        true
    }
}

impl Root<'_> {
    /// 先过滤，再跳过 start 个可见项。影子表只借用 RAM 名（含前页和目录），
    /// 不收集整份 FAT 目录。卷上没有应用目录时仍有派生端点预建的 RAM 根。
    fn fill(self, tree: &Tree, mut start: usize, out: &mut Output<'_>) -> Result<bool, u8> {
        let (path, hidden): (&[u8], &[&[u8]]) = match &self {
            Self::Public(_) => (b"", RESERVED),
            Self::Private { ram, .. } => (ram, &[]),
        };
        // The RAM root is an overlay, not the authority for the private
        // volume.  A client may remove the empty overlay directory; keep the
        // volume-backed view reachable instead of turning LIST/READDIR/STAT
        // into a false ST_NOENT while GET still resolves the same FAT path.
        let items = tree.dir_items(path);
        if items.is_none() {
            // dir_items also returns None for a file. A conflicting RAM file
            // is not an empty overlay and must not silently reveal FAT entries.
            if !matches!(&self, Self::Private { .. }) { return Err(ST_NOENT); }
            if !matches!(tree.stat(path), StatRes::Noent) { return Err(ST_BAD); }
        }
        let size = items.as_ref().map_or(0, ExactSizeIterator::len);
        let mut shadow = Vec::with_capacity(hidden.len() + size);
        shadow.extend_from_slice(hidden);
        for (name, ty) in items.into_iter().flatten() {
            if hidden.contains(&name) {
                continue;
            }
            shadow.push(name);
            if start != 0 {
                start -= 1;
            } else if !out.push(name, ty) {
                return Ok(true);
            }
        }
        match self {
            Self::Public(Some(f)) => {
                match out {
                    Output::List(buf, n) => *n = f.append_names(&shadow, buf, *n, b' '),
                    Output::Page(page) => return Ok(f.append_names_page(&shadow, page, start)),
                    Output::Count(n) => *n += f.count_root_names(&shadow) as u32,
                }
                Ok(false)
            }
            Self::Private {
                volume,
                fat: Some(f),
                ..
            } => match f.visit_dir(volume, &shadow, start, &mut |name, ty| out.push(name, ty)) {
                FatList::Names(more) => Ok(more),
                FatList::Noent => Ok(false),
                FatList::Bad | FatList::NotDir => Err(ST_BAD),
            },
            _ => Ok(false),
        }
    }

    /// 只处理逻辑根请求；卷上路径永远不来自 wire。
    pub fn reply(
        self,
        tree: &Tree,
        rep: &mut [u8; 256],
        txid: u32,
        req: Req<'_>,
        page: DirPage<'_>,
    ) -> usize {
        let mut names = [0u8; LIST_MAX];
        let (mut out, start) = match req {
            Req::List => (Output::List(&mut names, 0), 0),
            Req::Readdir { path: b"", start } => (Output::Page(page), start as usize),
            Req::Stat { path: b"" } => (Output::Count(0), 0),
            _ => return err_out(rep, txid, ST_BAD),
        };
        let more = match self.fill(tree, start, &mut out) {
            Ok(more) => more,
            Err(st) => return err_out(rep, txid, st),
        };
        match out {
            Output::List(buf, n) => encode_reply_list(rep, txid, &buf[..n]),
            Output::Page(page) => encode_reply_dir(rep, txid, page.names(), page.types(), more),
            Output::Count(n) => encode_reply_stat(rep, txid, TYPE_DIR, n),
        }
        .unwrap_or_else(|| trap())
    }
}

/// 公共根或普通子目录。普通子目录保持 RAM 命中即遮住卷上同名目录的语义。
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
    if name.is_empty() {
        let req = Req::Readdir {
            path: name,
            start: start as u32,
        };
        return Root::Public(fat.as_ref()).reply(tree, rep, txid, req, page);
    }
    let more = match tree.readdir_page(name, &mut page, start) {
        ReadDirRes::Page { more } => more,
        ReadDirRes::NotDir => return err_out(rep, txid, ST_BAD),
        ReadDirRes::Noent => {
            match fat
                .as_mut()
                .map(|f| f.readdir_page(fat_name, &mut page, start))
            {
                Some(FatList::Names(more)) => more,
                Some(FatList::NotDir | FatList::Bad) => return err_out(rep, txid, ST_BAD),
                Some(FatList::Noent) | None => return err_out(rep, txid, ST_NOENT),
            }
        }
    };
    encode_reply_dir(rep, txid, page.names(), page.types(), more).unwrap_or_else(|| trap())
}

/// 5 字节错误应答（st + 回显 txid）。
fn err_out(rep: &mut [u8; 256], txid: u32, st: u8) -> usize {
    encode_reply_status(rep, txid, st).unwrap_or_else(|| trap())
}
