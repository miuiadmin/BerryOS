//! Internal diagnostic classes for the production block read probe.

use berry_blkproto::ST_OK;
use berry_sys::{Status, BERRY_ERR_TIMEDOUT};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RpcFailure {
    Transport,
    ReplyTimeout,
    MalformedReply,
}

pub fn reply_wait(status: Status) -> Result<(), RpcFailure> {
    match status {
        0 => Ok(()),
        BERRY_ERR_TIMEDOUT => Err(RpcFailure::ReplyTimeout),
        _ => Err(RpcFailure::Transport),
    }
}

/// A non-OK status alone does not establish that a device is absent.
pub fn probe_reply(reply: Result<u8, RpcFailure>) -> Result<(), &'static [u8]> {
    match reply {
        Ok(ST_OK) => Ok(()),
        Ok(_) => Err(b"blkd read"),
        Err(RpcFailure::Transport) => Err(b"blkd transport"),
        Err(RpcFailure::ReplyTimeout) => Err(b"blkd reply timeout"),
        Err(RpcFailure::MalformedReply) => Err(b"blkd bad reply"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use berry_blkproto::{ST_BAD, ST_RANGE};
    use berry_sys::BERRY_ERR_BAD_HANDLE;

    #[test]
    fn only_an_expired_reply_wait_is_a_reply_timeout() {
        assert_eq!(reply_wait(0), Ok(()));
        assert_eq!(
            reply_wait(BERRY_ERR_TIMEDOUT),
            Err(RpcFailure::ReplyTimeout)
        );
        assert_eq!(reply_wait(BERRY_ERR_BAD_HANDLE), Err(RpcFailure::Transport));
    }

    #[test]
    fn driver_status_does_not_impersonate_transport_or_device_discovery() {
        assert_eq!(probe_reply(Ok(ST_OK)), Ok(()));
        for status in [ST_RANGE, ST_BAD] {
            assert_eq!(probe_reply(Ok(status)), Err(b"blkd read".as_slice()));
        }
        for (failure, label) in [
            (RpcFailure::Transport, b"blkd transport".as_slice()),
            (RpcFailure::ReplyTimeout, b"blkd reply timeout".as_slice()),
            (RpcFailure::MalformedReply, b"blkd bad reply".as_slice()),
        ] {
            assert_eq!(probe_reply(Err(failure)), Err(label));
        }
    }
}
