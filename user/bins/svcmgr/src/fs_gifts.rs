//! app_launch 文件授权。成功后句柄归调用者，直到 env send 迁移。
use crate::admission::FsGrant;
use berry_sys::{
    Handle, Rights, Status, RIGHT_DUPLICATE, RIGHT_READ, RIGHT_RECV, RIGHT_SEND, RIGHT_TRANSFER,
};

trait Ops {
    fn create(&mut self, size: u64, options: u32, out: &mut Handle) -> Status;
    fn commit(&mut self, h: Handle, offset: u64, size: u64) -> Status;
    fn duplicate(&mut self, h: Handle, rights: Rights, out: &mut Handle) -> Status;
    fn close(&mut self, h: Handle) -> Status;
    fn fork(&mut self, fs: Handle, id: &[u8]) -> Option<(Handle, u32)>;
}

struct Kernel<F>(F);
impl<F: FnMut(Handle, &[u8]) -> Option<(Handle, u32)>> Ops for Kernel<F> {
    fn create(&mut self, size: u64, options: u32, out: &mut Handle) -> Status {
        berry_sys::berry_vmo_create(size, options, out)
    }
    fn commit(&mut self, h: Handle, offset: u64, size: u64) -> Status {
        berry_sys::berry_vmo_commit(h, offset, size)
    }
    fn duplicate(&mut self, h: Handle, rights: Rights, out: &mut Handle) -> Status {
        berry_sys::berry_handle_duplicate(h, rights, out)
    }
    fn close(&mut self, h: Handle) -> Status {
        berry_sys::berry_handle_close(h)
    }
    fn fork(&mut self, fs: Handle, id: &[u8]) -> Option<(Handle, u32)> {
        (self.0)(fs, id)
    }
}

pub type Gifts = Result<Option<([Handle; 2], u32)>, &'static [u8]>;

pub fn prepare(
    grant: FsGrant,
    rootfs: Handle,
    fs: Handle,
    id: &[u8],
    fork: impl FnMut(Handle, &[u8]) -> Option<(Handle, u32)>,
) -> Gifts {
    assemble(&mut Kernel(fork), grant, rootfs, fs, id)
}

fn assemble(ops: &mut impl Ops, grant: FsGrant, rootfs: Handle, fs: Handle, id: &[u8]) -> Gifts {
    const PAGE: u64 = 4096;
    const RO: Rights = RIGHT_READ | RIGHT_TRANSFER;
    if grant != FsGrant::Absent && fs == 0 {
        return Err(b"fs none");
    }
    let mut vmo = 0;
    let mut endpoint = 0;
    let error: &[u8] = match grant {
        FsGrant::Absent => return Ok(None),
        FsGrant::Sandbox => {
            // 新建常规 VMO 只建账；commit_global 从 zero_frame_global 取零页。
            // 在请求私有端之前销毁强权源，任何一步失败均不回退主端点。
            let mut source = 0;
            let ready = ops.create(PAGE, 0, &mut source) == 0
                && source != 0
                && ops.commit(source, 0, PAGE) == 0
                && ops.duplicate(source, RO, &mut vmo) == 0
                && vmo != 0;
            let closed = source != 0 && ops.close(source) == 0;
            if ready && closed {
                if let Some((h, fork_txid)) = ops.fork(fs, id) {
                    if h != 0 && fork_txid != 0 {
                        return Ok(Some(([vmo, h], fork_txid)));
                    }
                    // A malformed fork result may still carry a live client
                    // endpoint.  Keep it in the common cleanup set so a zero
                    // generation cannot leak one handle per rejected launch.
                    endpoint = h;
                }
            }
            b"fs sb"
        }
        FsGrant::Main | FsGrant::TerminalMain => {
            // 保留旧主端授权，包括终端转赠给 bsh 所需的 DUP。
            let rights = RIGHT_SEND | RIGHT_RECV | RIGHT_TRANSFER | RIGHT_DUPLICATE;
            if ops.duplicate(rootfs, RO | RIGHT_DUPLICATE, &mut vmo) == 0
                && vmo != 0
                && ops.duplicate(fs, rights, &mut endpoint) == 0
                && endpoint != 0
            {
                return Ok(Some(([vmo, endpoint], 0)));
            }
            b"fs dup"
        }
    };
    for h in [endpoint, vmo] {
        if h != 0 {
            let _ = ops.close(h);
        }
    }
    Err(error)
}

#[cfg(test)]
mod tests;
