//! 受控文件存储门面（基于 `berry-fsclient` 单源 RPC）。
//!
//! 消除应用代码对 `fs_h()`、POSIX `open/read/write` 循环或裸 `fsproto` 帧的直接依赖。
//! 所有读取均带 `max_bytes` 上限防内存炸弹；写入经 `put_chunk + commit` 原子收口。

use alloc::vec::Vec;

pub use berry_fsclient::FsErr;

/// 存储错误（向应用层提供可编程消费的语义枚举）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StorageErr {
    /// 未取得符合应用 gifts 契约的 `fs` 端点。
    NotGranted,
    /// 路径不存在。
    NotFound,
    /// 文件体积超过安全上限。
    TooLarge,
    /// 参数或路径非法。
    InvalidPath,
    /// 写入冲突或通道异常。
    Io(FsErr),
}

impl From<FsErr> for StorageErr {
    fn from(e: FsErr) -> Self {
        match e {
            FsErr::NoFs => StorageErr::NotGranted,
            FsErr::Noent => StorageErr::NotFound,
            FsErr::Bad => StorageErr::InvalidPath,
            other => StorageErr::Io(other),
        }
    }
}

/// 抽象块读写传输接收 SDK 原始斜杠分段路径；`LiveFs` 在 RPC 边界转为 wire。
pub trait FsTransport {
    fn read_chunk(&self, path: &[u8], off: u32, buf: &mut [u8; berry_fsclient::RPC_BUF]) -> Result<(usize, bool), FsErr>;
    fn write_all_chunks(&self, path: &[u8], data: &[u8]) -> Result<(), FsErr>;
    fn exists(&self, path: &[u8]) -> Result<bool, FsErr>;
}

/// 校验沙箱相对路径（拒 `..`、`.`、前导 `/`、双斜杠 `//`、内嵌 NUL 与越界 `DATA/` 逃逸）。
pub fn validate_sandbox_path(path: &[u8]) -> Result<(), StorageErr> {
    encode_storage_path(path, &mut [0; berry_fsclient::PATH_MAX]).map(|_| ())
}

fn encode_storage_path<'a>(
    path: &[u8], out: &'a mut [u8; berry_fsclient::PATH_MAX],
) -> Result<&'a [u8], StorageErr> {
    let trimmed = path.strip_suffix(&[0]).unwrap_or(path);
    if trimmed.is_empty() || trimmed.contains(&0) || trimmed.starts_with(b"/") {
        return Err(StorageErr::InvalidPath);
    }
    let mut first = true;
    for seg in trimmed.split(|&b| b == b'/') {
        if seg.is_empty() || seg == b"." || seg == b".." {
            return Err(StorageErr::InvalidPath);
        }
        if first && seg.eq_ignore_ascii_case(b"DATA") {
            return Err(StorageErr::InvalidPath);
        }
        first = false;
    }
    let n = berry_fsclient::resolve_path(b"", trimmed, out).ok_or(StorageErr::InvalidPath)?;
    Ok(&out[..n])
}

/// 使用抽象传输分片读到 `more=false`（带 `max_bytes` 上限）。
/// 任一片失败均不返回已读前缀；并发更新下不承诺同版本文件快照。
pub fn read_all_with<T: FsTransport>(
    tr: &T,
    path: &[u8],
    max_bytes: usize,
) -> Result<Vec<u8>, StorageErr> {
    validate_sandbox_path(path)?;
    read_chunks(tr, path, max_bytes)
}

fn read_chunks<T: FsTransport>(tr: &T, path: &[u8], max_bytes: usize) -> Result<Vec<u8>, StorageErr> {
    let mut out = Vec::new();
    let mut buf = [0u8; berry_fsclient::RPC_BUF];
    let mut off = 0u32;
    loop {
        match tr.read_chunk(path, off, &mut buf) {
            Ok((n, more)) => {
                if n > buf.len() || (n == 0 && more) {
                    return Err(StorageErr::Io(FsErr::Rpc));
                }
                if out.len().saturating_add(n) > max_bytes {
                    return Err(StorageErr::TooLarge);
                }
                out.extend_from_slice(&buf[..n]);
                if !more {
                    break;
                }
                off = off.checked_add(n as u32).ok_or(StorageErr::TooLarge)?;
            }
            Err(e) => return Err(StorageErr::from(e)),
        }
    }
    Ok(out)
}

/// 使用抽象传输写文件并提交长度。
pub fn write_all_with<T: FsTransport>(
    tr: &T,
    path: &[u8],
    data: &[u8],
) -> Result<(), StorageErr> {
    validate_sandbox_path(path)?;
    tr.write_all_chunks(path, data).map_err(StorageErr::from)
}

/// 将一个私树文本文件按 LF 拆成记录。空行被忽略，记录数超帽时拒绝；
/// 该纯函数让应用可以在 SDK 门面上列记录，不必触碰 fs RPC 或裸 syscall。
pub fn split_records(data: &[u8], max_records: usize) -> Result<Vec<Vec<u8>>, StorageErr> {
    if data.iter().any(|&b| b == 0) || max_records == 0 {
        return Err(StorageErr::InvalidPath);
    }
    let mut records = Vec::new();
    for line in data.split(|&b| b == b'\n') {
        let line = line.strip_suffix(&[b'\r']).unwrap_or(line);
        if line.is_empty() { continue; }
        if records.len() >= max_records { return Err(StorageErr::TooLarge); }
        records.push(line.to_vec());
    }
    Ok(records)
}

#[cfg(not(test))]
mod runtime {
    pub use berry_fsclient::{commit, get_chunk, lookup, put_chunk};

    #[cfg(all(target_env = "musl", target_arch = "aarch64"))]
    pub fn gifts() -> (u32, u32) {
        (berry_libc::io::rootfs_h(), berry_libc::io::fs_h())
    }

    #[cfg(not(all(target_env = "musl", target_arch = "aarch64")))]
    pub fn gifts() -> (u32, u32) {
        (0, 0)
    }

    pub fn vmo_size(h: u32) -> Option<u64> {
        let mut size = 0;
        (berry_sys::berry_vmo_get_size(h, &mut size) == 0).then_some(size)
    }

    pub fn readable(h: u32) -> bool {
        // get_size 仅验类型；sys_vmo_read 即使长度为零也检查 RIGHT_READ。
        berry_sys::berry_vmo_read(h, &mut 0u8, 0, 0) == 0
    }
}

/// 保留无状态传输入口；直接调用也必须先判别槽位。
pub struct LiveFs;

impl FsTransport for LiveFs {
    fn read_chunk(
        &self, path: &[u8], off: u32, buf: &mut [u8; berry_fsclient::RPC_BUF],
    ) -> Result<(usize, bool), FsErr> {
        CheckedFs::probe()?.read_chunk(path, off, buf)
    }

    fn write_all_chunks(&self, path: &[u8], data: &[u8]) -> Result<(), FsErr> {
        CheckedFs::probe()?.write_all_chunks(path, data)
    }

    fn exists(&self, path: &[u8]) -> Result<bool, FsErr> {
        CheckedFs::probe()?.exists(path)
    }
}

/// 只在一笔操作内复用。应用文件 gifts 为 [VMO, fs, …]；rootfs_h() 是旧槽名，
/// $appdata 首槽是独立的 4096 B 只读零页，只有主端授权才交付 rootfs VMO。
/// 无 fs GUI 和 APPTOMB 的首槽是通道，次槽即便非零也不是 fs。此判别只防误发，
/// 不认证 VMO 内容或对端身份，也不授予能力。
struct CheckedFs(u32);

impl CheckedFs {
    fn probe() -> Result<Self, FsErr> {
        let (rootfs, fs) = runtime::gifts();
        if rootfs == 0
            || fs == 0
            || runtime::vmo_size(rootfs).unwrap_or(0) == 0
            || !runtime::readable(rootfs)
        {
            return Err(FsErr::NoFs);
        }
        Ok(Self(fs))
    }
}

impl FsTransport for CheckedFs {
    fn read_chunk(
        &self,
        path: &[u8],
        off: u32,
        buf: &mut [u8; berry_fsclient::RPC_BUF],
    ) -> Result<(usize, bool), FsErr> {
        let mut wire = [0; berry_fsclient::PATH_MAX];
        let path = encode_storage_path(path, &mut wire).map_err(|_| FsErr::Bad)?;
        runtime::get_chunk(self.0, path, off, buf)
    }

    fn write_all_chunks(&self, path: &[u8], data: &[u8]) -> Result<(), FsErr> {
        let mut wire = [0; berry_fsclient::PATH_MAX];
        let path = encode_storage_path(path, &mut wire).map_err(|_| FsErr::Bad)?;
        runtime::put_chunk(self.0, path, 0, data)?;
        runtime::commit(self.0, path, data.len() as u32)
    }

    fn exists(&self, path: &[u8]) -> Result<bool, FsErr> {
        let mut wire = [0; berry_fsclient::PATH_MAX];
        let path = encode_storage_path(path, &mut wire).map_err(|_| FsErr::Bad)?;
        match runtime::lookup(self.0, path) {
            Ok(()) => Ok(true),
            Err(FsErr::Noent) => Ok(false),
            Err(e) => Err(e),
        }
    }
}

/// 应用层存储门面（无状态零拷贝入口）。
pub struct Storage;

impl Storage {
    pub fn available() -> bool {
        CheckedFs::probe().is_ok()
    }

    pub fn read_all(path: &[u8], max_bytes: usize) -> Result<Vec<u8>, StorageErr> {
        validate_sandbox_path(path)?;
        read_chunks(&CheckedFs::probe()?, path, max_bytes)
    }

    pub fn write_all(path: &[u8], data: &[u8]) -> Result<(), StorageErr> {
        write_all_with(&LiveFs, path, data)
    }

    pub fn exists(path: &[u8]) -> Result<bool, StorageErr> {
        validate_sandbox_path(path)?;
        LiveFs.exists(path).map_err(StorageErr::from)
    }

    /// 列出私树中的文本记录（LF 分隔）。应用不获得原始端点；读写仍经
    /// `CheckedFs` 的 gift 判别与服务端 owner-domain 执法。
    pub fn list_records(path: &[u8], max_bytes: usize, max_records: usize) -> Result<Vec<Vec<u8>>, StorageErr> {
        let data = Self::read_all(path, max_bytes)?;
        split_records(&data, max_records)
    }

    /// 以一笔原子写事务追加文本记录。记录不能含 NUL/LF，缺席文件视为空树；
    /// 这是联系人/消息等应用的「新增记录」窄腰门面。
    pub fn add_record(path: &[u8], record: &[u8]) -> Result<(), StorageErr> {
        if record.is_empty() || record.iter().any(|&b| b == 0 || b == b'\n' || b == b'\r') {
            return Err(StorageErr::InvalidPath);
        }
        let mut data = match Self::read_all(path, berry_fsclient::FILE_SIZE_MAX as usize) {
            Ok(v) => v,
            Err(StorageErr::NotFound) => Vec::new(),
            Err(e) => return Err(e),
        };
        if !data.is_empty() { data.push(b'\n'); }
        data.extend_from_slice(record);
        Self::write_all(path, &data)
    }
}

// 仅替换 gifts、内核查询与 RPC 边界；实际入口、判别和路径编码均走生产逻辑。
#[cfg(test)]
mod runtime {
    use super::*;
    use std::cell::Cell;

    const ROOTFS: u32 = 11;
    const FS: u32 = 12;
    const WM: u32 = 13;
    const WM_ALIAS: u32 = 14;
    const LIFECYCLE: u32 = 15;
    const STATE: u32 = 16;
    const EMPTY: u32 = 17;
    const NO_READ: u32 = 18;

    thread_local! {
        static GIFTS: Cell<(u32, u32)> = const { Cell::new((0, 0)) };
        static SIZE_CALLS: Cell<usize> = const { Cell::new(0) };
        static READ_CHECKS: Cell<usize> = const { Cell::new(0) };
        static RPCS: Cell<usize> = const { Cell::new(0) };
    }

    pub fn gifts() -> (u32, u32) {
        GIFTS.get()
    }

    pub fn vmo_size(h: u32) -> Option<u64> {
        SIZE_CALLS.set(SIZE_CALLS.get() + 1);
        match h {
            ROOTFS | STATE | NO_READ => Some(4096),
            EMPTY => Some(0),
            _ => None,
        }
    }

    pub fn readable(h: u32) -> bool {
        READ_CHECKS.set(READ_CHECKS.get() + 1);
        matches!(h, ROOTFS | STATE | EMPTY)
    }

    fn rpc(h: u32, path: &[u8]) {
        RPCS.set(RPCS.get() + 1);
        assert_eq!(h, FS);
        assert_eq!(path, b"dir\0file");
    }

    pub fn get_chunk(h: u32, path: &[u8], off: u32, buf: &mut [u8; berry_fsclient::RPC_BUF])
        -> Result<(usize, bool), FsErr>
    {
        rpc(h, path);
        buf[0] = b"ab"[off as usize];
        Ok((1, off == 0))
    }

    pub fn put_chunk(h: u32, path: &[u8], off: u32, data: &[u8]) -> Result<(), FsErr> {
        rpc(h, path);
        assert_eq!((off, data), (0, b"ab".as_slice()));
        Ok(())
    }

    pub fn commit(h: u32, path: &[u8], size: u32) -> Result<(), FsErr> {
        rpc(h, path);
        assert_eq!(size, 2);
        Ok(())
    }

    pub fn lookup(h: u32, path: &[u8]) -> Result<(), FsErr> {
        rpc(h, path);
        Ok(())
    }

    #[test]
    fn absent_or_misleading_gifts_never_send_fs_rpc() {
        let path = b"dir/file";
        for pair in [
            (0, FS), (ROOTFS, 0), (WM, WM_ALIAS), (LIFECYCLE, STATE),
            (EMPTY, FS), (NO_READ, FS),
        ] {
            GIFTS.set(pair);
            assert!(!Storage::available(), "gifts={pair:?}");
            assert_eq!(Storage::read_all(path, 2), Err(StorageErr::NotGranted));
            assert_eq!(Storage::write_all(path, b"ab"), Err(StorageErr::NotGranted));
            assert_eq!(Storage::exists(path), Err(StorageErr::NotGranted));
            let mut buf = [0; berry_fsclient::RPC_BUF];
            assert_eq!(LiveFs.read_chunk(path, 0, &mut buf), Err(FsErr::NoFs));
            assert_eq!(LiveFs.write_all_chunks(path, b"ab"), Err(FsErr::NoFs));
            assert_eq!(LiveFs.exists(path), Err(FsErr::NoFs));
            assert_eq!(RPCS.get(), 0);
        }
    }

    #[test]
    fn reserved_app_path_is_not_a_missing_grant() {
        GIFTS.set((ROOTFS, FS));
        assert!(Storage::available());
        assert_eq!(Storage::write_all(b"DATA/APPQUIET/NOTE.TXT", b"tree-b-boot-payload"),
                   Err(StorageErr::InvalidPath));
        assert_eq!(RPCS.get(), 0);
    }

    #[test]
    fn rootfs_pair_is_checked_once_per_operation_not_per_chunk() {
        GIFTS.set((ROOTFS, FS));
        assert!(Storage::available());
        assert_eq!(RPCS.get(), 0);
        let path = b"dir/file";
        assert_eq!(Storage::read_all(path, 2), Ok(b"ab".to_vec()));
        assert_eq!((SIZE_CALLS.get(), READ_CHECKS.get(), RPCS.get()), (2, 2, 2));
        assert_eq!(Storage::write_all(path, b"ab"), Ok(()));
        assert_eq!(Storage::exists(path), Ok(true));
        assert_eq!((SIZE_CALLS.get(), READ_CHECKS.get(), RPCS.get()), (4, 4, 5));
        GIFTS.set((WM, WM_ALIAS));
        assert_eq!(Storage::read_all(path, 2), Err(StorageErr::NotGranted));
        assert_eq!(RPCS.get(), 5);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::BTreeMap;

    struct MemFs {
        files: RefCell<BTreeMap<Vec<u8>, Vec<u8>>>,
    }

    impl FsTransport for MemFs {
        fn read_chunk(
            &self,
            path: &[u8],
            off: u32,
            buf: &mut [u8; berry_fsclient::RPC_BUF],
        ) -> Result<(usize, bool), FsErr> {
            let map = self.files.borrow();
            let Some(data) = map.get(path) else {
                return Err(FsErr::Noent);
            };
            let start = off as usize;
            if start >= data.len() {
                return Ok((0, false));
            }
            let end = (start + 64).min(data.len());
            let n = end - start;
            buf[..n].copy_from_slice(&data[start..end]);
            Ok((n, end < data.len()))
        }

        fn write_all_chunks(&self, path: &[u8], data: &[u8]) -> Result<(), FsErr> {
            self.files.borrow_mut().insert(path.to_vec(), data.to_vec());
            Ok(())
        }

        fn exists(&self, path: &[u8]) -> Result<bool, FsErr> {
            Ok(self.files.borrow().contains_key(path))
        }
    }

    struct ReadScript<'a> {
        replies: RefCell<core::slice::Iter<'a, Result<(usize, bool), FsErr>>>,
    }

    impl FsTransport for ReadScript<'_> {
        fn read_chunk(
            &self, _path: &[u8], _off: u32, buf: &mut [u8; berry_fsclient::RPC_BUF],
        ) -> Result<(usize, bool), FsErr> {
            buf.fill(b'x');
            *self.replies.borrow_mut().next().expect("unexpected read")
        }

        fn write_all_chunks(&self, _path: &[u8], _data: &[u8]) -> Result<(), FsErr> {
            unreachable!("read fixture")
        }

        fn exists(&self, _path: &[u8]) -> Result<bool, FsErr> {
            unreachable!("read fixture")
        }
    }

    fn scripted_read(replies: &[Result<(usize, bool), FsErr>]) -> Result<Vec<u8>, StorageErr> {
        let fs = ReadScript { replies: RefCell::new(replies.iter()) };
        read_all_with(&fs, b"settings.cfg", 4096)
    }

    #[test]
    fn first_read_failure_is_not_absence_even_when_retry_succeeds() {
        for (first, expected) in [
            (Err(FsErr::Rpc), StorageErr::Io(FsErr::Rpc)),
            (Ok((4, false)), StorageErr::TooLarge),
            (Err(FsErr::NoFs), StorageErr::NotGranted),
        ] {
            let replies = [first, Ok((3, false))];
            let fs = ReadScript { replies: RefCell::new(replies.iter()) };
            assert_eq!(read_all_with(&fs, b"NOTE.TXT", 3), Err(expected));
            assert_eq!(read_all_with(&fs, b"NOTE.TXT", 3), Ok(b"xxx".to_vec()));
        }
    }

    #[test]
    fn incomplete_read_reports_file_disappearance() {
        assert_eq!(scripted_read(&[Ok((3, true)), Err(FsErr::Noent)]), Err(StorageErr::NotFound));
    }

    #[test]
    fn incomplete_read_rejects_empty_continuations() {
        assert_eq!(scripted_read(&[Ok((0, false))]), Ok(Vec::new()));
        assert_eq!(scripted_read(&[Ok((0, true))]), Err(StorageErr::Io(FsErr::Rpc)));
        assert_eq!(scripted_read(&[Ok((3, true)), Ok((0, false))]), Ok(b"xxx".to_vec()));
        assert_eq!(scripted_read(&[Ok((berry_fsclient::RPC_BUF + 1, false))]), Err(StorageErr::Io(FsErr::Rpc)));
    }

    #[test]
    fn incomplete_read_never_converts_a_late_error_to_eof() {
        for (reply, expected) in [
            (Err(FsErr::NoFs), StorageErr::NotGranted),
            (Err(FsErr::Conflict), StorageErr::Io(FsErr::Conflict)),
            (Err(FsErr::Rpc), StorageErr::Io(FsErr::Rpc)),
            (Ok((0, true)), StorageErr::Io(FsErr::Rpc)),
            (Ok((berry_fsclient::RPC_BUF + 1, true)), StorageErr::Io(FsErr::Rpc)),
        ] {
            let replies = [Ok((3, true)), reply];
            let fs = ReadScript { replies: RefCell::new(replies.iter()) };
            assert_eq!(read_all_with(&fs, b"settings.cfg", 3), Err(expected));
        }
    }

    #[test]
    fn exact_read_budget_still_requires_a_terminal_reply() {
        for (last, expected) in [(0, Ok(b"xxx".to_vec())), (1, Err(StorageErr::TooLarge))] {
            let replies = [Ok((3, true)), Ok((last, false))];
            let fs = ReadScript { replies: RefCell::new(replies.iter()) };
            assert_eq!(read_all_with(&fs, b"settings.cfg", 3), expected);
            assert_eq!(fs.replies.borrow().len(), 0);
        }
    }

    #[test]
    fn storage_paths_are_representable_in_the_fs_protocol() {
        let mut wire = [0xa5; berry_fsclient::PATH_MAX];
        for path in [b"profiles/local.cfg".as_slice(), b"profiles/local.cfg\0"] {
            assert_eq!(validate_sandbox_path(path), Ok(()));
            assert_eq!(encode_storage_path(path, &mut wire), Ok(b"profiles\0local.cfg".as_slice()));
        }
        assert_eq!(encode_storage_path(b"local.cfg\0", &mut wire), Ok(b"local.cfg".as_slice()));
        assert_eq!(
            validate_sandbox_path(&[b'a'; berry_fsclient::NAME_MAX + 1]),
            Err(StorageErr::InvalidPath),
        );
        assert_eq!(validate_sandbox_path(b"bad name.cfg"), Err(StorageErr::InvalidPath));
    }

    #[test]
    fn roundtrip_multi_chunk_and_cap_enforcement() {
        let fs = MemFs { files: RefCell::new(BTreeMap::new()) };
        let payload = vec![0x42u8; 200]; // 超过单次 64B 分片，强制多轮迭代
        write_all_with(&fs, b"CONF.CFG\0", &payload).unwrap();
        let got = read_all_with(&fs, b"CONF.CFG\0", 512).unwrap();
        assert_eq!(got, payload);

        let err = read_all_with(&fs, b"CONF.CFG\0", 128).unwrap_err();
        assert_eq!(err, StorageErr::TooLarge);

        assert_eq!(read_all_with(&fs, b"NOPE\0", 512).unwrap_err(), StorageErr::NotFound);
        assert_eq!(read_all_with(&fs, b"", 512).unwrap_err(), StorageErr::InvalidPath);
        assert_eq!(read_all_with(&fs, b"../etc/passwd", 512).unwrap_err(), StorageErr::InvalidPath);
        assert_eq!(read_all_with(&fs, b"/DATA/OTHER/secret", 512).unwrap_err(), StorageErr::InvalidPath);
        assert_eq!(write_all_with(&fs, b"DATA/OTHER/x", b"1").unwrap_err(), StorageErr::InvalidPath);
        assert_eq!(write_all_with(&fs, b"a//b", b"1").unwrap_err(), StorageErr::InvalidPath);
    }

    #[test]
    fn record_helpers_split_and_reject_bad_records() {
        assert_eq!(split_records(b"alice\n\r\nbob\r\n", 4).unwrap(), vec![b"alice".to_vec(), b"bob".to_vec()]);
        assert_eq!(split_records(b"a\nb", 1), Err(StorageErr::TooLarge));
        assert_eq!(split_records(b"a\0b", 4), Err(StorageErr::InvalidPath));
        let fs = MemFs { files: RefCell::new(BTreeMap::new()) };
        write_all_with(&fs, b"records.txt", b"one\ntwo").unwrap();
        assert_eq!(split_records(&read_all_with(&fs, b"records.txt", 64).unwrap(), 4).unwrap(),
                   vec![b"one".to_vec(), b"two".to_vec()]);
    }
}
