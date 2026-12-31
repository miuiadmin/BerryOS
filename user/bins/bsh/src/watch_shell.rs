//! Lightweight watch face. Built only with watch-small (1 MiB, no heap growth).
//! The reference board has no wall-clock provider: display elapsed MM:SS on
//! demand, not a made-up time of day. A touch takes another split. No timer,
//! frame subscription, font cache, FS, application or desktop service handle.

use berry_guiproto as gp;
use berry_libc::io::{app_cli_h, gift3_h, stdin_h, wm_cli_h};
use berry_sys::*;
use berry_ui::{desc::{Props, TextBuf, TextProps, TextStyle, ViewKind, ViewSpec}, sem::{self, WatchSemanticRequest}, Ui};
use berry_guiproto::tree_query as tq;
use berry_gfx::cmd::Color;
use berry_gfx::font::FontSize;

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
fn split(w: usize, h: usize, wid: u16, seconds: usize) -> u64 {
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
    done.present_seq.into()
}

const WATCH_RECORDS: usize = 4;
const WATCH_WIRE_BYTES: usize = WATCH_RECORDS * tq::RECORD_LEN;

struct SemanticFace {
    ui: Ui<5>,
    time: berry_ui::NodeId,
    frame_seq: u64,
    session: tq::Session,
    request_seq: u32,
    scratch: [sem::A11yRegion; WATCH_RECORDS],
    wire: [u8; WATCH_WIRE_BYTES],
    screen_off: bool,
}

impl SemanticFace {
    fn text_spec(label: &[u8], key: u64) -> ViewSpec {
        ViewSpec {
            kind: ViewKind::Text,
            key,
            props: Props::Text(TextProps {
                style: TextStyle::new(Color { r: 0xe4, g: 0xfa, b: 0xff }, FontSize::S8x16),
                text: TextBuf::new(label).expect("watch semantic text"),
            }),
        }
    }

    fn new(w: usize, h: usize, screen_off: bool) -> Self {
        let mut ui = Ui::<5>::new(w as u32, h as u32);
        let root = ui.root();
        let time = ui.add(root, Self::text_spec(b"00:00", 1)).expect("watch time node");
        let power = ui.add(root, Self::text_spec(b"power", 2)).expect("watch power node");
        let touch = ui.add(root, Self::text_spec(b"touch", 3)).expect("watch touch node");
        let face = ui.add(root, Self::text_spec(b"watch", 4)).expect("watch face node");
        for (node, label) in [(time, b"00:00".as_slice()), (power, b"power".as_slice()),
                              (touch, b"touch".as_slice()), (face, b"watch".as_slice())] {
            ui.set_a11y(node, berry_ui::ROLE_TEXT, label).expect("watch semantic a11y");
        }
        Self {
            ui,
            time,
            frame_seq: 0,
            session: tq::Session::default(),
            request_seq: 0,
            scratch: [sem::A11yRegion {
                node_id: 0, parent_id: 0, x: 0, y: 0, w: 0, h: 0, role: 0,
                actions: 0, state: 0, label_len: 0, label: [0; sem::A11Y_LABEL_MAX],
            }; WATCH_RECORDS],
            wire: [0; WATCH_WIRE_BYTES],
            screen_off,
        }
    }

    fn set_time(&mut self, seconds: usize) {
        let mut label = [0u8; 5];
        label[0] = b'0' + ((seconds / 600) % 10) as u8;
        label[1] = b'0' + ((seconds / 60) % 10) as u8;
        label[2] = b':';
        label[3] = b'0' + ((seconds / 10) % 6) as u8;
        label[4] = b'0' + (seconds % 10) as u8;
        self.ui.set_text(self.time, &label).expect("watch time text");
        self.ui.set_a11y(self.time, berry_ui::ROLE_TEXT, &label).expect("watch time a11y");
    }

    fn reject(&mut self, raw: &[u8]) -> Option<[u8; tq::REPLY_LEN]> {
        self.session.answer(raw, &mut [], || None)
    }

    fn handle(&mut self, ch: Handle, raw: &[u8], vmo: Handle) {
        let req = tq::Request::parse(raw);
        // Each short-lived berryctl invocation starts its own TREE_QUERY v1
        // sequence at 1.  The watch endpoint is resident, so a new seq=1 is
        // the explicit session boundary; reset only after a prior request has
        // been observed, preserving strict monotonicity within each command.
        if req.is_some_and(|r| r.seq == 1) && self.request_seq != 0 {
            self.session = tq::Session::default();
            self.request_seq = 0;
        }
        if let Some(req) = req { self.request_seq = req.seq; }
        let reply = if req.is_none() || vmo == 0 {
            self.reject(raw)
        } else if self.screen_off || req.is_some_and(|r| r.capacity as usize > WATCH_WIRE_BYTES) {
            self.reject(raw)
        } else {
            // A zero-length write still checks RIGHT_WRITE before touching the
            // VMO.  This gives a capability-negative reply without committing
            // a tree sequence or mutating caller bytes.
            let mut probe = 0u8;
            if berry_vmo_write(vmo, &probe, 0, 0) != 0 {
                self.reject(raw)
            } else {
                self.wire.fill(0xa5);
                let frame = self.frame_seq;
                let result = self.ui.dump_watch_a11y_snapshot(
                    WatchSemanticRequest::new(true, self.screen_off),
                    &mut self.scratch,
                    &mut self.wire,
                );
                let bytes = match result {
                    Ok(bytes) => bytes,
                    Err(_) => {
                        let reply = self.reject(raw);
                        if let Some(rep) = reply {
                            assert_eq!(berry_channel_send(ch, rep.as_ptr(), rep.len(), core::ptr::null(), 0), 0);
                        }
                        let _ = berry_handle_close(vmo);
                        return;
                    }
                };
                let data = &self.wire[..bytes];
                let session = &mut self.session;
                let mut payload = [0u8; WATCH_WIRE_BYTES];
                let rep = session.answer(raw, &mut payload, || Some((frame, data)));
                match rep.and_then(|rep| req.and_then(|r| tq::parse_reply(r, &rep).map(|parsed| (rep, parsed)))) {
                    Some((rep, tq::Reply::Snapshot { bytes, .. })) => {
                        if berry_vmo_write(vmo, payload.as_ptr(), 0, bytes) != 0 { None } else { Some(rep) }
                    }
                    Some((rep, _)) => Some(rep),
                    None => None,
                }
            }
        };
        if let Some(req) = req {
            let status = reply.as_ref().map_or(0xff, |rep| rep[8]);
            println!("watch-shell: tq seq={} cap={} status={status}", req.seq, req.capacity);
        }
        if let Some(rep) = reply {
            assert_eq!(berry_channel_send(ch, rep.as_ptr(), rep.len(), core::ptr::null(), 0), 0);
        }
        if vmo != 0 { let _ = berry_handle_close(vmo); }
    }
}

fn recv_query(face: &mut SemanticFace, ch: Handle) {
    let mut bytes = [0u8; 256];
    let mut hs = [0 as Handle; 8];
    let (mut n, mut nh) = (bytes.len(), hs.len());
    if berry_channel_recv(ch, bytes.as_mut_ptr(), &mut n, hs.as_mut_ptr(), &mut nh) != 0 {
        return;
    }
    for &h in &hs[..nh] { face.handle(ch, &bytes[..n], h); }
    if nh == 0 { face.handle(ch, &bytes[..n], 0); }
}

fn main() {
    assert_eq!(std::env::args().nth(1).as_deref(), Some("--boot-ack"));
    let screen_off = std::env::args().nth(2).as_deref() == Some("--screen-off");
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
    let mut face = SemanticFace::new(w.into(), h.into(), screen_off);
    face.frame_seq = split(w.into(), h.into(), wid, 0);
    if screen_off {
        // The fixture must commit a real display OFF before acknowledging it.
        power(gp::POWER_OFF);
        println!("watch-shell: power off committed");
    }
    assert_eq!(berry_channel_send(ack, &1, 1, std::ptr::null(), 0), 0);
    let _ = berry_handle_close(ack);
    let query = app_cli_h();
    // Only a separately built diagnostic face supplies a one-shot external
    // stimulus. The production face never arms a timer or wakes on a query.
    #[cfg(feature = "watch-cycle-probe")]
    if screen_off {
        let until = now() + 62_000_000_000;
        assert_eq!(berry_thread_sleep(until), 0);
        assert!(now() >= until);
        power(gp::POWER_NORMAL);
        face.screen_off = false;
        println!("watch-shell: cycle wake committed");
    }
    loop {
        if face.screen_off {
            if query == 0 { break; }
            let mut observed = 0;
            assert_eq!(berry_object_wait_one(query, SIGNAL_READABLE, u64::MAX, &mut observed), 0);
            recv_query(&mut face, query);
            continue;
        }
        let n = gp::encode_input_poll_req(&mut msg, gp::INPUT_EVENTS_MAX as u8);
        let reply = if query == 0 {
            rpc(input, &msg[..n])
        } else {
            assert_eq!(berry_channel_send(input, msg.as_ptr(), n, core::ptr::null(), 0), 0);
            // Query is first so a ready semantic request cannot be starved by
            // inputd's long-wait response stream; this remains one blocking
            // wait_many call, not a polling loop.
            let handles = [query, input];
            let signals = [SIGNAL_READABLE, SIGNAL_READABLE];
            loop {
                let mut idx = 0usize;
                let mut observed = 0;
                assert_eq!(berry_object_wait_many(handles.as_ptr(), signals.as_ptr(), 2, u64::MAX, &mut idx, &mut observed), 0);
                if idx == 0 {
                    recv_query(&mut face, query);
                    continue;
                }
                let mut reply = [0u8; 256];
                let mut hs = [0 as Handle; 8];
                let (mut nr, mut nh) = (reply.len(), hs.len());
                assert_eq!(berry_channel_recv(input, reply.as_mut_ptr(), &mut nr, hs.as_mut_ptr(), &mut nh), 0);
                for &h in &hs[..nh] { let _ = berry_handle_close(h); }
                break reply[..nr].to_vec();
            }
        };
        match gp::parse_input_events_rep(&reply) {
            Some(Ok(batch)) => {
                if (0..batch.count()).any(|i| batch.event(i).is_some_and(|e| e.phase == gp::PHASE_DOWN)) {
                    let seconds = ((now() - start) / 1_000_000_000) as usize;
                    face.set_time(seconds);
                    face.frame_seq = split(w.into(), h.into(), wid, seconds);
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
