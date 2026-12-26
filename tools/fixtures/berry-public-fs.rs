//! Test-only ordinary public endpoint client. Runs before the private app.
mod fork_check;
use std::io::Read;

#[used]
static CRT: unsafe extern "C" fn() = berry_libc::berry_crt0_anchor;

fn main() {
    let mut input = Vec::new();
    std::io::stdin().read_to_end(&mut input).unwrap();
    assert_eq!(input.len(), 64);
    let fs = berry_libc::io::fs_h();
    assert_ne!(fs, 0);
    fork_check::rejected(fs);
    // The public endpoint is also forbidden from naming the reserved private
    // tree; this alias form exercises the same FAT11 first-key shield used by
    // the private owner check.
    fork_check::cross_domain_write(fs, b"SBX.\0APPQUIET\0NOTE.TXT");
    println!("FSGIFT public cross-ipc=ST_BAD");
    // A public file with the very same path must not shadow the private note.
    if berry_fsclient::lookup(fs, b"DATA\0NOTE.TXT").is_ok() {
        println!("FSGIFT public FAT subdirectory ok");
    } else {
        berry_fsclient::mkdir(fs, b"DATA").unwrap();
        println!("FSGIFT public RAM directory ok");
    }
    berry_fsclient::mkdir(fs, b"DATA\0APPQUIET").unwrap();
    let note = b"DATA\0APPQUIET\0NOTE.TXT";
    berry_fsclient::put_chunk(fs, note, 0, b"public").unwrap();
    berry_fsclient::commit(fs, note, 6).unwrap();
    berry_fsclient::lookup(fs, note).unwrap();
    println!("FSGIFT public fork denied; same-name public note ready");
}
