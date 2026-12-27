//! Fixed-window EFI boot face. GOP is a linear aperture, not a hardware
//! swapchain: rotate two RAM VMOs, blit the new front and confirm scanout
//! before notifying init on the reverse side of the console channel.
use super::*;
use berry_libc::io::self_vmar_h;
use berry_sys::{x86_ipc, X86IpcRequest, IPC_VMO_CREATE, IPC_VMO_MAP, RIGHT_READ, RIGHT_WRITE};

pub(super) struct Frames {
    planes: [&'static mut [u8]; 2],
    seq: u32,
    w: usize,
    h: usize,
    stride: usize,
    fmt: PixelFormat,
}

fn plane(index: usize, bytes: usize) -> &'static mut [u8] {
    let len = bytes.next_multiple_of(4096);
    let base = FB_VA as usize + ((index + 1) << 22);
    // Same request shape as bsh's eagerly committed VMO, including implicit
    // current VMAR. The generic guest syscall surface stays unchanged.
    let mut create = X86IpcRequest {
        op: IPC_VMO_CREATE,
        n: len as u64,
        ..X86IpcRequest::default()
    };
    if self_vmar_h() == 0
        || len > 4 << 20
        || x86_ipc(&mut create) != 0
        || x86_ipc(&mut X86IpcRequest {
            op: IPC_VMO_MAP,
            n: create.out,
            buf: base as u64,
            aux: u64::from(RIGHT_READ | RIGHT_WRITE),
            ..X86IpcRequest::default()
        }) != 0
    {
        eprintln!("guifbd: frame VMAR failed slot={index}; park");
        berry_libc::park();
    }
    // SAFETY: disjoint fixed VA, committed by this process. Both handles and
    // mappings remain pinned until the supervisor revokes the whole window.
    unsafe { core::slice::from_raw_parts_mut(base as *mut u8, bytes) }
}

impl Frames {
    pub(super) fn start(
        splash: Option<Splash>,
        w: usize,
        h: usize,
        stride: usize,
        fmt: PixelFormat,
        ch: Handle,
    ) -> Self {
        let bytes = stride * h;
        let mut pair = Self {
            planes: [plane(0, bytes), plane(1, bytes)],
            seq: 0,
            w,
            h,
            stride,
            fmt,
        };
        if splash
            .and_then(|mut s| s.paint_frame0(pair.planes[0]))
            .is_none()
        {
            eprintln!("guifbd: boot face unavailable; park");
            berry_libc::park();
        }
        pair.present(ch);
        pair
    }

    // Boot diagnostics arrive on the real console pipe, not the WM client.
    // Keep the splash background and paint the latest status on the back VMO.
    pub(super) fn poll(&mut self, ch: Handle) -> bool {
        let mut msg = [0u8; 256];
        let (mut nb, mut nh) = (msg.len(), 0);
        match berry_channel_recv(
            ch,
            msg.as_mut_ptr(),
            &mut nb,
            core::ptr::null_mut(),
            &mut nh,
        ) {
            BERRY_ERR_AGAIN => return false,
            0 if nb > 0 && nh == 0 => (),
            _ => berry_libc::park(),
        }
        let [a, b] = &mut self.planes;
        let (front, back) = if self.seq & 1 == 1 { (a, b) } else { (b, a) };
        back.copy_from_slice(front);
        let mut con = guifbd::console(back, self.w, self.h, self.stride, self.fmt)
            .unwrap_or_else(|| berry_libc::park());
        guifbd::ConsoleText::default().write(&mut con, &msg[..nb], CON_FG, CON_BG);
        self.present(ch);
        true
    }

    fn present(&mut self, ch: Handle) {
        let slot = self.seq as usize & 1;
        let plane = &self.planes[slot];
        let mut rgb = 2166136261u32;
        for y in 0..self.h {
            for x in 0..self.w {
                let off = y * self.stride + x * 4;
                // SAFETY: the same validated geometry bounds both mappings.
                // The device is PCD/PWT. Never compare the reserved X byte.
                let word = unsafe {
                    let p = plane.as_ptr().add(off).cast::<u32>().read();
                    ((FB_VA as usize + off) as *mut u32).write_volatile(p);
                    p
                };
                let seen = px(self.stride, x, y) & 0xffffff;
                if seen != word & 0xffffff {
                    eprintln!("guifbd: GOP readback mismatch; park");
                    berry_libc::park();
                }
                // Independent QMP PPM check: FNV over visible RGB words.
                let color = match self.fmt {
                    PixelFormat::Rgbx => seen,
                    PixelFormat::Bgrx => seen.swap_bytes() >> 8,
                };
                rgb = (rgb ^ color).wrapping_mul(16777619);
            }
        }
        self.seq = self.seq.wrapping_add(1);
        let done = gp::FrameDoneRep {
            status: gp::FRAME_PRESENTED,
            credits: 1,
            present_seq: self.seq,
            presented_ns: now_ns(),
        };
        let mut rep = [0; 16];
        let n = gp::encode_frame_done_rep(&mut rep, &done);
        println!(
            "guifbd: GOP flip seq={} slot={slot} rgb={rgb:08x}",
            self.seq
        );
        send_rep(ch, &rep[..n]);
    }
}
