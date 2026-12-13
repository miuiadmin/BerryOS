//! Scripted loopback peer shared by the VNC unit tests and CLI tests.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};

pub(crate) fn read_n(s: &mut TcpStream, n: usize) -> Vec<u8> {
    let mut b = vec![0u8; n];
    s.read_exact(&mut b).unwrap();
    b
}

pub(crate) fn server_write(s: &mut TcpStream, b: &[u8]) {
    s.write_all(b).unwrap();
    s.flush().unwrap();
}

pub(crate) fn rfb_exchange_version(s: &mut TcpStream) {
    server_write(s, b"RFB 003.008\n");
    assert_eq!(read_n(s, 12), b"RFB 003.008\n");
}

pub(crate) fn rfb_offer_types(s: &mut TcpStream, types: &[u8]) -> Vec<u8> {
    server_write(s, &[types.len() as u8]);
    server_write(s, types);
    read_n(s, 1)
}

/// ClientInit -> ServerInit (BGRX 32bpp truecolor, name "t").
pub(crate) fn rfb_server_init(s: &mut TcpStream, w: u16, h: u16) {
    assert_eq!(read_n(s, 1), [1]); // shared
    let mut init = Vec::new();
    init.extend_from_slice(&w.to_be_bytes());
    init.extend_from_slice(&h.to_be_bytes());
    init.extend_from_slice(&[32, 24, 0, 1, 0, 255, 0, 255, 0, 255, 16, 8, 0, 0, 0, 0]);
    init.extend_from_slice(&1u32.to_be_bytes());
    init.push(b't');
    server_write(s, &init);
}

pub(crate) fn rfb_none(s: &mut TcpStream, w: u16, h: u16) {
    rfb_exchange_version(s);
    assert_eq!(rfb_offer_types(s, &[1]), [1]);
    server_write(s, &[0, 0, 0, 0]); // SecurityResult ok
    rfb_server_init(s, w, h);
}

/// Spawn a scripted RFB peer; return the port to dial.
pub(crate) fn spawn_rfb(script: impl FnOnce(TcpStream) + Send + 'static) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        let (s, _) = listener.accept().unwrap();
        script(s);
    });
    port
}
