//! Host-side RSP client for talking to a target `probe::Session`.
//!
//! `berry-rspproto::probe::Session` is the target-side state machine: it reads
//! requests and emits replies.  This module is the opposite half.  It writes
//! one framed request, consumes the target ACK when present, then returns the
//! next valid framed packet while letting the shared frame decoder discard
//! serial-log noise and malformed frames.

use std::io::{Read, Write};
use std::time::{Duration, Instant};

use berry_rspproto::frame::{self, Event};

use crate::error::{BerryError, Result};

/// A request/response RSP client over any blocking byte stream.
pub struct Client<T> {
    io: T,
    decoder: frame::Decoder,
    timeout: Duration,
}

impl<T: Read + Write> Client<T> {
    /// Create a client with a bounded wait for each response packet.
    pub fn new(io: T, timeout: Duration) -> Self {
        Self {
            io,
            decoder: frame::Decoder::new(),
            timeout,
        }
    }

    /// Send a request without waiting for a packet reply.
    ///
    /// This is used for `c` after the script has already observed the desired
    /// stop: the target is deliberately allowed to resume, and the caller can
    /// then send `D` or close the stream without waiting for another stop.
    pub fn send(&mut self, body: &[u8]) -> Result<()> {
        self.write_frame(body)
    }

    /// Send one request and return the first valid response packet.
    ///
    /// A target ACK (`+`) is consumed when present; a target NAK (`-`) is a
    /// protocol error. `c`/`s` stop replies are allowed to arrive without an
    /// ACK because the Berry target emits the stop packet directly after the
    /// human stop cue. Events outside a complete frame and rejected frames are
    /// ignored so a shared UART carrying boot logs remains usable.
    pub fn request(&mut self, body: &[u8]) -> Result<Vec<u8>> {
        self.write_frame(body)?;
        let deadline = Instant::now() + self.timeout;
        let mut noise_since_request = false;
        let mut bytes = [0u8; 256];
        loop {
            if Instant::now() >= deadline {
                return Err(BerryError::timeout(format!(
                    "timed out waiting for RSP reply to `{}`",
                    String::from_utf8_lossy(body)
                )));
            }
            let n = match self.io.read(&mut bytes) {
                Ok(n) => n,
                Err(e)
                    if e.kind() == std::io::ErrorKind::TimedOut
                        || e.kind() == std::io::ErrorKind::WouldBlock =>
                {
                    return Err(BerryError::timeout(format!(
                        "timed out waiting for RSP reply: {e}"
                    )));
                }
                Err(e) => return Err(BerryError::device(format!("RSP read: {e}"))),
            };
            if n == 0 {
                return Err(BerryError::device("RSP peer disconnected before replying"));
            }
            for &byte in &bytes[..n] {
                if !matches!(byte, b'$' | b'+' | b'-' | b'#' | b'0'..=b'9' | b'a'..=b'f' | b'A'..=b'F')
                {
                    noise_since_request = true;
                }
                let Some(event) = self.decoder.push(byte) else {
                    continue;
                };
                match event {
                    Event::Ack(true) => noise_since_request = false,
                    Event::Ack(false) => {
                        // A '-' embedded in a console line is not an RSP NAK;
                        // the frame decoder reports both as Ack(false), so use
                        // the observed out-of-band text to discard log noise.
                        if noise_since_request {
                            noise_since_request = false;
                            continue;
                        }
                        return Err(BerryError::protocol("RSP target rejected request"));
                    }
                    Event::Packet(data) => return Ok(data.to_vec()),
                    Event::Rejected(_) => noise_since_request = false,
                }
            }
        }
    }

    /// Wait for a human stop cue on a shared console/RSP byte stream.
    ///
    /// The target prints this line while stopped and only then starts reading
    /// RSP requests. Bytes before the cue are intentionally treated as
    /// console noise; the first request is written only after this returns.
    pub fn wait_for_cue(&mut self, cue: &[u8]) -> Result<()> {
        if cue.is_empty() {
            return Ok(());
        }
        let deadline = Instant::now() + self.timeout;
        let mut seen = Vec::new();
        let mut bytes = [0u8; 256];
        loop {
            if Instant::now() >= deadline {
                return Err(BerryError::timeout(format!(
                    "timed out waiting for stop cue `{}`",
                    String::from_utf8_lossy(cue)
                )));
            }
            let n = match self.io.read(&mut bytes) {
                Ok(n) => n,
                Err(e)
                    if e.kind() == std::io::ErrorKind::TimedOut
                        || e.kind() == std::io::ErrorKind::WouldBlock =>
                {
                    return Err(BerryError::timeout(format!(
                        "timed out waiting for stop cue: {e}"
                    )));
                }
                Err(e) => return Err(BerryError::device(format!("RSP stop cue read: {e}"))),
            };
            if n == 0 {
                return Err(BerryError::device("RSP peer disconnected before stop cue"));
            }
            seen.extend_from_slice(&bytes[..n]);
            if seen.windows(cue.len()).any(|window| window == cue) {
                return Ok(());
            }
            // Keep enough suffix for a cue split across two reads without
            // letting a chatty serial console grow this buffer without bound.
            let keep = cue.len().saturating_sub(1).max(1);
            if seen.len() > keep {
                let start = seen.len() - keep;
                seen.drain(..start);
            }
        }
    }

    /// Recover the wrapped stream after a caller finishes a scripted session.
    pub fn into_inner(self) -> T {
        self.io
    }

    fn write_frame(&mut self, body: &[u8]) -> Result<()> {
        let mut frame_buf = [0u8; frame::CAP * 2 + 8];
        let len = frame::encode(body, &mut frame_buf)
            .map_err(|e| BerryError::protocol(format!("RSP request frame: {e:?}")))?;
        self.io
            .write_all(&frame_buf[..len])
            .map_err(|e| BerryError::device(format!("RSP write: {e}")))?;
        self.io
            .flush()
            .map_err(|e| BerryError::device(format!("RSP flush: {e}")))
    }
}
