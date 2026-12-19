//! 生产形只读诊断：rootfs 显式使能时，沿启动器闲置的 stdin 槽交付独立会话。
//! 不注册反向 APP_SVC op、不借用按键权限、不导出标签。单线程监督泵逐次发起，
//! 一个请求只转移一页专用 VMO 的写端；校验后擦写再用，结束或失败关闭两柄。
use super::*;
use gp::tree_query::{MAX_BYTES, RECORD_LEN, Reply, Request, parse_reply};

static CLIENT: AtomicU32 = AtomicU32::new(0);

pub(super) fn provision() -> Option<(Handle, Handle)> {
    if !prod_form() || gui_off() || DESKTOP_KEYS.load(Ordering::Relaxed) != 0 {
        return None;
    }
    let (off, 1) = cpio_find(H_ROOTFS, b"etc/tree-query")? else {
        return None;
    };
    let mut enabled = 0;
    if berry_vmo_read(H_ROOTFS, &mut enabled, off, 1) != 0 || enabled != b'1' {
        return None;
    }
    channel_pair_try()
}

fn close(h: Handle) {
    if h != 0 {
        let _ = berry_handle_close(h);
    }
}

// 仅提交成功的 spawn。换代先撤旧端；旧 VMO 由下一圈监督泵释放。
pub(super) fn replace(h: Handle) {
    close(CLIENT.swap(h, Ordering::Relaxed));
}

#[derive(Default)]
pub(super) struct Probe {
    endpoint: Handle,
    page: Handle,
    seq: u32,
    frame: u64,
    bytes: usize,
    until: u64,
}

impl Probe {
    pub(super) fn handle(&self) -> Handle {
        self.endpoint
    }

    pub(super) fn tick(&mut self, console: Handle) {
        let h = CLIENT.load(Ordering::Relaxed);
        if self.endpoint != h {
            close(self.page);
            *self = Self {
                endpoint: h,
                ..Self::default()
            };
        }
        if h == 0 {
            return;
        }
        match self.advance(console) {
            Some(false) => return,
            Some(true) => eco_note(console, b"tq done"),
            None => eco_note(console, b"tq error"),
        }
        close(self.page);
        replace(0);
        *self = Self::default();
    }

    fn request(&self) -> Request {
        Request {
            seq: self.seq,
            capacity: if self.seq == 2 { 1 } else { MAX_BYTES as u32 },
        }
    }

    #[inline(never)]
    fn advance(&mut self, console: Handle) -> Option<bool> {
        let mut data = [0xa5; MAX_BYTES];
        if self.seq == 0 {
            if berry_vmo_create(4096, 0, &mut self.page) != 0
                || berry_vmo_commit(self.page, 0, 4096) != 0
            {
                return None;
            }
            eco_note(console, b"tq prod armed");
        } else {
            if now() >= self.until {
                return None;
            }
            let mut msg = [0; 256];
            let mut n = msg.len();
            let mut gifts = [0; 8];
            let mut count = gifts.len();
            match berry_channel_recv(
                self.endpoint,
                msg.as_mut_ptr(),
                &mut n,
                gifts.as_mut_ptr(),
                &mut count,
            ) {
                BERRY_ERR_AGAIN => return Some(false),
                0 => (),
                _ => return None,
            }
            for &h in &gifts[..count] {
                close(h);
            }
            if count != 0 || berry_vmo_read(self.page, data.as_mut_ptr(), 0, MAX_BYTES) != 0 {
                return None;
            }
            match parse_reply(self.request(), &msg[..n])? {
                Reply::Snapshot {
                    frame_seq,
                    tree_seq,
                    bytes,
                } if self.seq != 2 => {
                    if tree_seq != (self.seq / 2 + 1) as u64
                        || frame_seq < self.frame
                        || bytes == 0
                        || data[bytes..].iter().any(|&b| b != 0xa5)
                    {
                        return None;
                    }
                    for record in data[..bytes].chunks_exact(RECORD_LEN) {
                        if !gp::tree_query::valid_record(record) { return None; }
                    }
                    self.frame = frame_seq;
                    self.bytes = bytes;
                    report(
                        console,
                        &[
                            (b"eco: tq seq=", self.seq as u64),
                            (b" tree=", tree_seq),
                            (b" frame=", frame_seq),
                            (b" entries=", (bytes / RECORD_LEN) as u64),
                        ],
                        b"\n",
                    );
                }
                Reply::TooSmall { required }
                    if self.seq == 2
                        && required == self.bytes
                        && data.iter().all(|&b| b == 0xa5) =>
                {
                    report(
                        console,
                        &[(b"eco: tq seq=2 small required=", required as u64)],
                        b" unchanged\n",
                    );
                }
                _ => return None,
            }
            if self.seq == 3 {
                return Some(true);
            }
            data.fill(0xa5);
        }
        self.seq += 1;
        let req = self.request().encode()?;
        let mut writer = 0;
        if berry_vmo_write(self.page, data.as_ptr(), 0, MAX_BYTES) != 0
            || berry_handle_duplicate(self.page, RIGHT_WRITE | RIGHT_TRANSFER, &mut writer) != 0
        {
            return None;
        }
        if berry_channel_send(self.endpoint, req.as_ptr(), req.len(), &writer, 1) != 0 {
            close(writer);
            return None;
        }
        self.until = now().saturating_add(120_000_000_000);
        Some(false)
    }
}

fn report(console: Handle, fields: &[(&[u8], u64)], suffix: &[u8]) {
    let mut line = [0; 144];
    let mut n = 0;
    for &(key, value) in fields {
        line[n..n + key.len()].copy_from_slice(key);
        n = append_u64_dec(&mut line, n + key.len(), value);
    }
    line[n..n + suffix.len()].copy_from_slice(suffix);
    let _ = send_retry(console, line.as_ptr(), n + suffix.len());
}
