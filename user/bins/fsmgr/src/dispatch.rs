//! 根目录视图。宿主挂具与服务循环共用这份分派逻辑，不依赖通道或 berry-libc。

use berry_fsproto::{
    encode_reply_dir, encode_reply_list, encode_reply_stat, encode_reply_status, DirPage, Req,
    LIST_MAX, ST_BAD, ST_NOENT, TYPE_DIR,
};
use berry_fstree::{ReadDirRes, Tree};

use crate::fat::{Fat, FatList};
use crate::trap;

// FAT 8.3 的空扩展名与省略扩展名等价；只保留完整首段，不影响 SBX.TXT 等普通名。
const RESERVED: &[&[u8]] = &[b"SBX", b"SBX."];

pub fn public_reserved(path: &[u8]) -> bool {
    RESERVED.contains(&path.split(|&b| b == 0).next().unwrap_or_default())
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
        let items = tree.dir_items(path).ok_or(ST_NOENT)?;
        let mut shadow = Vec::with_capacity(hidden.len() + items.len());
        shadow.extend_from_slice(hidden);
        for (name, ty) in items {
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
