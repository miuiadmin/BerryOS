//! Lightweight watch face. Built only with watch-small (1 MiB, no heap growth).
//! The reference board has no wall-clock provider: display elapsed MM:SS on
//! demand, not a made-up time of day. A touch takes another split. No timer,
//! frame subscription, font cache, FS, application or desktop service handle.

use berry_guiproto as gp;
use berry_libc::io::{gift3_h, stdin_h, wm_cli_h};
use berry_sys::*;

#[used]
static CRT0_SEED: unsafe extern "C" fn() = berry_libc::berry_crt0_anchor;

fn now() -> u64 {
    let mut ns = 0;
    assert_eq!(berry_clock_read(CLOCK_MONOTONIC, &mut ns), 0);
    ns
}

// One request in flight. Unknown ownership or a malformed reply ends the
// session; in particular, never reuse a buffer after a failed release.
fn exchange(ch: Handle, msg: &[u8], gifts: &[Handle], expected: usize) -> (Vec<u8>, Handle) {
    let gift = if gifts.is_empty() { std::ptr::null() } else { gifts.as_ptr() };
    assert_eq!(berry_channel_send(ch, msg.as_ptr(), msg.len(), gift, gifts.len()), 0);
    let mut signals = 0;
    assert_eq!(berry_object_wait_one(ch, SIGNAL_READABLE, u64::MAX, &mut signals), 0);
    let mut bytes = [0; 256];
    let mut hs = [0; 8];
    let (mut n, mut nh) = (bytes.len(), hs.len());
    assert_eq!(berry_channel_recv(ch, bytes.as_mut_ptr(), &mut n, hs.as_mut_ptr(), &mut nh), 0);
    assert_eq!(nh, expected);
    (bytes[..n].to_vec(), hs[0])
}

fn rpc(ch: Handle, msg: &[u8]) -> Vec<u8> {
    exchange(ch, msg, &[], 0).0
}

fn present(req: gp::PresentReq, gifts: &[Handle]) -> Vec<u8> {
    let mut msg = [0; 256];
    let n = gp::encode_present_req(&mut msg, &req).expect("present request");
    let (reply, returned) = exchange(wm_cli_h(), &msg[..n], gifts, usize::from(req == gp::PresentReq::ReleaseWait));
    if returned != 0 { let _ = berry_handle_close(returned); }
    reply
}

fn power(mode: u8) {
    let reply = present(gp::PresentReq::PowerMode { mode }, &[]);
    assert_eq!(gp::parse_status_rep(&reply), Some(gp::ST_OK));
}

// Four 3x5 digits on black. The dedicated frame VMO is never mapped into
// the heap; rasterize just the active rows into a single reusable scanline.
fn split(w: usize, h: usize, wid: u16, seconds: usize) {
    const DIGITS: [u16; 10] = [
        0b111_101_101_101_111, 0b010_110_010_010_111, 0b111_001_111_100_111,
        0b111_001_111_001_111, 0b101_101_111_001_001, 0b111_100_111_001_111,
        0b111_100_111_101_111, 0b111_001_001_001_001, 0b111_101_111_101_111,
        0b111_101_111_001_111,
    ];
    let scale = (w / 21).min(h / 9);
    assert!(scale != 0 && w <= 4096 && h <= 4096);
    let size = (w * h * 4).next_multiple_of(4096) as u64;
    let mut vmo = 0;
    assert_eq!(berry_vmo_create(size, 0, &mut vmo), 0);
    assert_eq!(berry_vmo_commit(vmo, 0, size), 0);
    let mut row = vec![0u32; 17 * scale];
    let digits = [seconds / 600 % 10, seconds / 60 % 10, seconds / 10 % 6, seconds % 10];
    for y in 0..5 {
        row.fill(0);
        for (&d, x) in digits.iter().zip([0, 4, 10, 14]) {
            for col in 0..3 {
                if DIGITS[d] & (1 << (14 - 3 * y - col)) != 0 {
                    row[(x + col) * scale..][..scale].fill(0x00e4faff);
                }
            }
        }
        if y == 1 || y == 3 { row[8 * scale..][..scale].fill(0x00ff735a); }
        for i in 0..scale {
            let at = ((h - 5 * scale) / 2 + y * scale + i) * w + (w - row.len()) / 2;
            assert_eq!(berry_vmo_write(vmo, row.as_ptr().cast(), (at * 4) as u64, row.len() * 4), 0);
        }
    }
    let mut alias = 0;
    assert_eq!(berry_handle_duplicate(vmo, RIGHT_READ | RIGHT_TRANSFER, &mut alias), 0);
    let submit = gp::PresentReq::Submit {
        surface_id: wid.into(), buffer_id: 1, flags: gp::SUBMIT_F_DAMAGE_FULL,
        rate_hint: 0, target_present_ns: 0, rect_count: 0,
        rects: [gp::Rect { x: 0, y: 0, w: 0, h: 0 }; gp::DAMAGE_MAX],
    };
    let frame_token = gp::parse_submit_ack(&present(submit, &[alias])).filter(|&t| t != 0).expect("submit");
    let done = gp::parse_frame_done_rep(&present(gp::PresentReq::FrameCallback { frame_token }, &[]))
        .expect("frame callback");
    assert_eq!(done.status, gp::FRAME_PRESENTED);
    let release = gp::parse_release_rep(&present(gp::PresentReq::ReleaseWait, &[])).expect("release");
    assert_eq!((release.count, release.buffer_ids[0]), (1, 1));
    assert_eq!(berry_handle_close(vmo), 0);
    println!("watch-shell: presented seq={} split={seconds}", done.present_seq);
}

fn main() {
    assert_eq!(std::env::args().nth(1).as_deref(), Some("--boot-ack"));
    let (wm, input, ack) = (wm_cli_h(), gift3_h(), stdin_h());
    assert!(wm != 0 && input != 0 && ack != 0);
    let mut msg = [0; 256];
    let n = gp::encode_wm_getinfo_req(&mut msg);
    let info = gp::parse_wm_getinfo_rep(&rpc(wm, &msg[..n])).expect("window server");
    assert_eq!(info.version_wm, gp::VER_WM);
    let display = gp::parse_getinfo_rep(&present(gp::PresentReq::Getinfo, &[])).expect("display");
    assert_eq!(display.version_present, gp::VER_PRESENT);
    assert!(display.format_bits & gp::FMT_XRGB8888 != 0);
    let (w, h) = (info.disp_w, info.disp_h);
    assert_eq!((display.display_w, display.display_h), (w.into(), h.into()));
    let n = gp::encode_wm_create_req(&mut msg, &gp::WmCreateReq {
        layer: gp::WM_LAYER_APP, flags: gp::WM_CREATE_F_AVOID_SYS, parent: 0, group: 0, x: 0, y: 0, w, h,
    }).expect("window request");
    let (created, owner) = exchange(wm, &msg[..n], &[], 1);
    let wid = gp::parse_wm_create_ack(&created).filter(|&id| id != 0).expect("window");
    let n = gp::encode_input_sub_req(&mut msg, gp::DELIVERY_BATCHED);
    assert_eq!(gp::parse_status_rep(&rpc(input, &msg[..n])), Some(gp::ST_OK));
    let start = now();
    power(gp::POWER_NORMAL);
    split(w.into(), h.into(), wid, 0);
    assert_eq!(berry_channel_send(ack, &1, 1, std::ptr::null(), 0), 0);
    let _ = berry_handle_close(ack);
    loop {
        let n = gp::encode_input_poll_req(&mut msg, gp::INPUT_EVENTS_MAX as u8);
        let reply = rpc(input, &msg[..n]);
        match gp::parse_input_events_rep(&reply) {
            Some(Ok(batch)) => {
                if (0..batch.count()).any(|i| batch.event(i).is_some_and(|e| e.phase == gp::PHASE_DOWN)) {
                    split(w.into(), h.into(), wid, ((now() - start) / 1_000_000_000) as usize);
                }
            }
            Some(Err(gp::ST_EAGAIN)) => continue, // inputd long-wait expiry, no frame
            _ => break,
        }
    }
    // No pending credits, VMO, timers or input requests survive shutdown.
    power(gp::POWER_OFF);
    let _ = berry_handle_close(owner);
}
