//! Pure PS/2 AUX packet framing for the x86 i8042 backend.
//!
//! The controller presents a three-byte packet on the AUX stream.  This
//! module deliberately stops at framing: the raw packet is forwarded through
//! the existing keyboard stdin Links pair, where gui-inputd translates it to
//! the existing EV_REL/EV_KEY input format.  No syscall, wire op, or new ABI
//! is involved.

/// A PS/2 AUX packet is exactly three bytes.
pub(crate) const PACKET_LEN: usize = 3;

/// First-byte bit that is always set for a synchronized PS/2 packet.
const SYNC: u8 = 1 << 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Decoder {
    packet: [u8; PACKET_LEN],
    len: usize,
}

impl Decoder {
    pub(crate) const fn new() -> Self {
        Self { packet: [0; PACKET_LEN], len: 0 }
    }

    pub(crate) fn reset(&mut self) {
        self.len = 0;
    }

    /// Consume one AUX byte and return a complete raw packet when available.
    ///
    /// The first byte must carry the PS/2 synchronization bit.  Data bytes are
    /// intentionally opaque here; their sign and button fields belong to the
    /// inputd decoder, which already owns the pointer event normalization.
    pub(crate) fn feed(&mut self, byte: u8) -> Option<[u8; PACKET_LEN]> {
        if self.len == 0 {
            if byte & SYNC == 0 {
                return None;
            }
            self.packet[0] = byte;
            self.len = 1;
            return None;
        }

        self.packet[self.len] = byte;
        self.len += 1;
        if self.len < PACKET_LEN {
            return None;
        }

        let packet = self.packet;
        self.len = 0;
        Some(packet)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waits_for_sync_and_three_bytes() {
        let mut d = Decoder::new();
        assert_eq!(d.feed(0x00), None);
        assert_eq!(d.feed(0x09), None);
        assert_eq!(d.feed(0x05), None);
        assert_eq!(d.feed(0xfb), Some([0x09, 0x05, 0xfb]));
        assert_eq!(d.feed(0x08), None);
    }

    #[test]
    fn data_bytes_are_not_mistaken_for_sync() {
        let mut d = Decoder::new();
        assert_eq!(d.feed(0x28), None);
        assert_eq!(d.feed(0xff), None);
        assert_eq!(d.feed(0x80), Some([0x28, 0xff, 0x80]));
    }

    #[test]
    fn malformed_prefix_does_not_poison_next_packet() {
        let mut d = Decoder::new();
        assert_eq!(d.feed(0x01), None);
        assert_eq!(d.feed(0x02), None);
        assert_eq!(d.feed(0x0b), None);
        assert_eq!(d.feed(0x01), None);
        assert_eq!(d.feed(0x02), Some([0x0b, 0x01, 0x02]));
    }
}
