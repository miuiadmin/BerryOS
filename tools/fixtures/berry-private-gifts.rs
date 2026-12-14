//! Test-only application. Never added to the platform catalog or release image.
mod fork_check;
use berry_sdk::{AppContext, Storage};
use berry_sys::{
    berry_handle_duplicate, berry_vmar_map, berry_vmo_get_size, berry_vmo_read, berry_vmo_write,
    BERRY_ERR_ACCESS_DENIED, RIGHT_READ,
};
use std::process::ExitCode;

berry_sdk::app_entry!("bin/appquiet", run);

fn run(_: &AppContext) -> ExitCode {
    let first = berry_libc::io::rootfs_h(); // fixed ABI slot, NOT a root volume
    let mut size = 0;
    assert_eq!(berry_vmo_get_size(first, &mut size), 0);
    assert_eq!(size, 4096);
    for chunk in 0..8 {
        let mut buf = [0xa5u8; 512];
        assert_eq!(berry_vmo_read(first, buf.as_mut_ptr(), chunk * 512, 512), 0);
        assert!(buf.iter().all(|&byte| byte == 0));
    }
    let mut dup = 0;
    assert_eq!(
        berry_handle_duplicate(first, RIGHT_READ, &mut dup),
        BERRY_ERR_ACCESS_DENIED
    );
    assert_eq!(dup, 0);
    // Use a resident stack byte: a lazy literal page may fail the user-pointer
    // check with EFAULT before the VMO permission check is reached.
    let byte = std::hint::black_box(1u8);
    assert_eq!(
        berry_vmo_write(first, &byte, 0, 1),
        BERRY_ERR_ACCESS_DENIED
    );
    let mut addr = 0;
    let vmar = berry_libc::io::self_vmar_h();
    assert_ne!(vmar, 0);
    assert_eq!(
        berry_vmar_map(vmar, 0, first, 0, &mut addr, 4096, RIGHT_READ),
        BERRY_ERR_ACCESS_DENIED
    );
    assert_eq!(addr, 0);
    println!("FSGIFT blank=4096 write=denied dup=denied map=denied");

    assert!(Storage::available());
    fork_check::rejected(berry_libc::io::fs_h());
    println!("FSGIFT private fork denied");
    assert!(!Storage::exists(b"NOTE.TXT").unwrap());
    let contents = b"private-bytes";
    Storage::write_all(b"NOTE.TXT", contents).unwrap();
    assert!(Storage::exists(b"NOTE.TXT").unwrap());
    assert_eq!(
        Storage::read_all(b"NOTE.TXT", contents.len()).unwrap(),
        contents
    );
    println!("FSGIFT private storage roundtrip ok");
    ExitCode::SUCCESS
}
