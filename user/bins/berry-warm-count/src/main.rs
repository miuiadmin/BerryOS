//! Test-only ELF. Driver and service have disjoint channels and run in different
//! processes. Faults live only here, never in the supervisor or the wire codec.
use berry_libc::{io, lifecycle as app};
use berry_lifecycle::{self as lc, warm};
use berry_svcctl::{self as ctl, RestartPlan, RestartReceipt, RestartVerdict, SvcCtlReq};
use berry_sys::*;

#[used]
static CRT0: unsafe extern "C" fn() = berry_libc::berry_crt0_anchor;

fn send(h: Handle, bytes: &[u8]) {
    // One outstanding frame on a private channel (no shared writers).
    assert_eq!(
        classify_send(berry_channel_send(
            h,
            bytes.as_ptr(),
            bytes.len(),
            std::ptr::null(),
            0
        )),
        SendOutcome::Queued
    );
}

fn recv(h: Handle, buf: &mut [u8]) -> usize {
    let mut now = 0;
    assert_eq!(berry_clock_read(CLOCK_MONOTONIC, &mut now), 0);
    let mut obs = 0;
    assert_eq!(
        berry_object_wait_one(h, SIGNAL_READABLE, now + 90_000_000_000, &mut obs),
        0
    );
    let mut n = buf.len();
    let mut nh = 0;
    assert_eq!(
        berry_channel_recv(h, buf.as_mut_ptr(), &mut n, std::ptr::null_mut(), &mut nh),
        0
    );
    n
}

fn drive() {
    let h = io::gift2_h();
    assert_ne!(h, 0);
    assert_eq!(io::state_h(), 0);
    let mut request = [0; ctl::WARM_REQUEST_MAX];
    let mut reply = [0; RestartReceipt::LEN];
    let mut rpc = |slot: &[u8], generation| {
        let plan = RestartPlan {
            slot,
            generation,
            abi_revision: 1,
            schema_epoch: 1,
            state_vmo: (),
        };
        let n = ctl::encode_req(&mut request, SvcCtlReq::WarmRestart(plan)).unwrap();
        send(h, &request[..n]);
        let n = recv(h, &mut reply);
        reply[..n].to_vec()
    };
    assert_eq!(rpc(b"gui-wmd", 1), [ctl::ST_DENIED]);
    assert_eq!(rpc(b"warm-count", 2), [ctl::ST_BAD]);
    for generation in 1..=7 {
        let wire = rpc(b"warm-count", generation);
        let receipt = RestartReceipt::parse(&wire, generation).unwrap();
        let text = match receipt.verdict {
            RestartVerdict::Healthy {
                saved,
                restored,
                probed,
            } => {
                format!("Healthy saved={saved} restored={restored} probed={probed}")
            }
            RestartVerdict::ColdReset(reason) => format!("cold_reset {reason:?}"),
        };
        io::console_write(format!("warm: gen={generation} {text}\n").as_bytes());
        // Every replay must be rejected without touching the live process. The
        // round trip also lets the supervisor drain this line before the next plan.
        assert_eq!(rpc(b"warm-count", generation), [ctl::ST_BAD]);
    }
}

fn park() -> ! {
    loop {
        let mut obs = 0;
        let _ = berry_object_wait_one(io::lifecycle_h(), SIGNAL_READABLE, u64::MAX, &mut obs);
    }
}

fn serve(born: u32, restoring: bool) {
    let h = io::lifecycle_h();
    assert!(h != 0 && io::state_h() != 0);
    if restoring && born == 5 {
        park(); // suppress RESTORED, not the save
    }
    let mut buf = vec![0; lc::PAYLOAD_CAP];
    let mut counter = lc::Counter::new();
    match app::state_restore(&mut buf) {
        app::LcRestore::Fresh if !restoring => {
            counter.on_up();
            assert_eq!(counter.on_beat(), app::lifecycle_beat());
        }
        app::LcRestore::Restored(n) if restoring => {
            // The protocol counter is restored by libc. Health independently
            // reports the application value obtained from BWRM, not that ACK.
            let warm::WarmHandoffVerdict::RestoreOk(payload) =
                warm::verify_warm_handoff(&buf[..n], 1, 1)
            else {
                return;
            };
            counter.on_restored(u32::from_le_bytes(payload.try_into().unwrap()));
        }
        _ => return,
    }
    let mut frame = [0; lc::FRAME_SZ];
    loop {
        assert_eq!(recv(h, &mut frame), lc::FRAME_SZ);
        match lc::decode_frame(&frame).tag {
            lc::TAG_PROBE if restoring => {
                if born == 6 {
                    park()
                } // restore ACK alone is not health
                lc::encode_frame(&mut frame, lc::TAG_PROBED, counter.current());
                send(h, &frame);
            }
            lc::TAG_PAUSESV1 => {
                if born == 6 {
                    park()
                } // no SAVED for request 7
                let abi = if born == 1 { 2 } else { 1 };
                let schema = if born == 2 { 2 } else { 1 };
                let n = warm::encode_warm_handoff(
                    &mut buf,
                    abi,
                    0,
                    schema,
                    &counter.current().to_le_bytes(),
                )
                .unwrap();
                if born == 3 {
                    buf[n - 1] ^= 1;
                } // valid BTMB CRC, bad inner CRC
                assert_eq!(app::state_save(&buf[..n]), app::LcSave::Ok);
                park(); // supervisor owns stop/reap after checking the snapshot
            }
            _ => return,
        }
    }
}

fn main() {
    // The remaining two optional bootstrap gift slots must always be empty.
    assert_eq!((io::app_cli_h(), io::input_h()), (0, 0));
    let mut args = std::env::args().skip(1);
    match args.next().as_deref() {
        Some("drive") => drive(),
        Some(kind @ ("fresh" | "restore")) => {
            serve(args.next().unwrap().parse().unwrap(), kind == "restore")
        }
        _ => std::process::exit(2),
    }
}
