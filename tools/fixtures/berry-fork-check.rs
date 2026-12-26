use berry_fsproto as proto;
use berry_sys::*;

pub fn rejected(fs: Handle) {
    // Complete valid control frame including both gifts. The service must
    // reject it because of the receiving endpoint, not because parsing fails.
    let mut req = [0; 40];
    let n = proto::encode_fork_sandbox(&mut req, 123, b"APPQUIET").unwrap();
    let (mut reply, mut server, mut client, mut candidate) = (0, 0, 0, 0);
    assert_eq!(berry_channel_create(0, &mut reply, &mut server), 0);
    assert_eq!(berry_channel_create(0, &mut client, &mut candidate), 0);
    let gifts = [server, candidate];
    assert_eq!(
        berry_channel_send(fs, req.as_ptr(), n, gifts.as_ptr(), 2),
        0
    );
    let mut now = 0;
    assert_eq!(berry_clock_read(CLOCK_MONOTONIC, &mut now), 0);
    let mut obs = 0;
    assert_eq!(
        berry_object_wait_one(reply, SIGNAL_READABLE, now + 10_000_000_000, &mut obs),
        0
    );
    let mut response = [0; 256];
    let mut len = response.len();
    let mut nh = 0;
    assert_eq!(
        berry_channel_recv(
            reply,
            response.as_mut_ptr(),
            &mut len,
            core::ptr::null_mut(),
            &mut nh
        ),
        0
    );
    assert_eq!(len, proto::HDR);
    assert_eq!(proto::hdr_txid(&response[..len]), Some(123));
    assert_eq!(response[0], proto::ST_BAD);
    assert_eq!(berry_handle_close(reply), 0);
    assert_eq!(berry_handle_close(client), 0);
}

/// Send a valid write frame straight to the live fsproto endpoint, bypassing
/// the SDK's slash-path InvalidPath guard.  The service must reject a private
/// sender naming another app's physical SBX tree with the real WR status and
/// the same txid (not turn it into a missing-path response).
pub fn cross_domain_write(fs: Handle, path: &[u8]) {
    let txid = 0xA1B2_C3D4;
    let mut req = [0u8; 256];
    let n = proto::encode_put(&mut req, txid, 0, path, 0, b"cross-domain").unwrap();
    let (mut reply, mut server) = (0, 0);
    assert_eq!(berry_channel_create(0, &mut reply, &mut server), 0);
    assert_eq!(berry_channel_send(fs, req.as_ptr(), n, &server, 1), 0);
    let mut now = 0;
    assert_eq!(berry_clock_read(CLOCK_MONOTONIC, &mut now), 0);
    let mut obs = 0;
    assert_eq!(
        berry_object_wait_one(reply, SIGNAL_READABLE, now + 10_000_000_000, &mut obs),
        0
    );
    let mut response = [0u8; 256];
    let mut len = response.len();
    let mut nh = 0;
    assert_eq!(
        berry_channel_recv(
            reply,
            response.as_mut_ptr(),
            &mut len,
            core::ptr::null_mut(),
            &mut nh,
        ),
        0
    );
    assert_eq!(proto::hdr_txid(&response[..len]), Some(txid));
    assert_eq!(
        proto::parse_reply_wr(&response[..len]),
        Some(Err(proto::ST_BAD))
    );
    assert_eq!(berry_handle_close(reply), 0);
    println!("cross-domain RPC refused txid={txid:08x} st=ST_BAD");
}
