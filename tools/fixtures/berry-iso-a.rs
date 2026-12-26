//! Runtime-isolation fixture A (sandbox owner).  It is never shipped.
use berry_sdk::{AppContext, Storage};
use berry_sys::{
    berry_channel_send, berry_handle_duplicate, berry_vmo_commit, berry_vmo_create,
    berry_vmo_read, berry_vmo_write, runtime_debug_request, RIGHT_READ, RIGHT_TRANSFER,
};
use std::process::ExitCode;

berry_sdk::app_entry!("bin/appquiet", run);

const MARKER: &[u8; 15] = b"iso-a-vmo-write";

fn run(_: &AppContext) -> ExitCode {
    let debug = berry_libc::io::runtime_debug_h();
    assert_ne!(debug, 0);

    let mut vmo = 0;
    assert_eq!(berry_vmo_create(4096, 0, &mut vmo), 0);
    assert_eq!(berry_vmo_commit(vmo, 0, 4096), 0);
    assert_eq!(berry_vmo_write(vmo, MARKER.as_ptr(), 0, MARKER.len()), 0);

    // Keep the owner handle private; only a READ|TRANSFER duplicate is sent to
    // svcmgr's UserDebug gift server for opaque identity comparison.
    let mut gift = 0;
    assert_eq!(
        berry_handle_duplicate(vmo, RIGHT_READ | RIGHT_TRANSFER, &mut gift),
        0
    );
    let mut payload = [0u8; 8];
    let n = runtime_debug_request(&mut payload, berry_sys::RUNTIME_DEBUG_REGISTER_VMO);
    assert_eq!(berry_channel_send(debug, payload.as_ptr(), n, &gift, 1), 0);
    let mut check = [0u8; 15];
    assert_eq!(berry_vmo_read(vmo, check.as_mut_ptr(), 0, check.len()), 0);
    assert_eq!(&check, MARKER);
    Storage::write_all(b"NOTE.TXT", MARKER).unwrap();
    println!("ISO_A owner_write=persisted");
    ExitCode::SUCCESS
}
