//! ktest 专用的受限调试会话。仅解释两个测试指令，不把协议地址转为指针。
use crate::{
    frame,
    packet::{self, Packet, Parsed, Point},
};

/// 外层：一字节序号 + 完整 RSP 帧 + 大端 CRC16，传输层负责十六进制行编码。
pub const MAX_REQUEST: usize = 64;

/// CRC-16/CCITT-FALSE，覆盖序号与内层帧。
pub fn crc(bytes: &[u8]) -> u16 {
    let mut r = 0xffffu16;
    for &b in bytes {
        r ^= u16::from(b) << 8;
        for _ in 0..8 {
            r = if r & 0x8000 != 0 {
                (r << 1) ^ 0x1021
            } else {
                r << 1
            };
        }
    }
    r
}

/// 应答语义，停止记录由内核按 trapface 合同生成。
#[derive(Debug, PartialEq, Eq)]
pub enum Reply {
    /// 断点位已设置或已清除。
    Ok,
    /// 停止在 pc，true 为断点，false 为单步。
    Stopped(u64, bool),
    /// 测试函数已返回，携带结果。
    Exited(u8),
    /// 显式分离。
    Detached,
}

/// 内建目标：1000 加一、1004 加二、1008 返回。唯一断点位是 1004。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Session {
    next: u8,
    index: u8,
    value: u8,
    armed: bool,
    hit: bool,
    closed: bool,
}

impl Session {
    /// 清除断点和停止原因，从当前检查点继续到返回；重复调用不重执行。
    pub fn disconnect(&mut self) -> u8 {
        self.armed = false;
        self.hit = false;
        while self.index < 2 {
            self.step();
        }
        self.closed = true;
        self.value
    }

    fn step(&mut self) {
        self.value += self.index + 1;
        self.index += 1;
        self.hit = false;
    }

    /// 拒绝坏校验、重复、乱序、粘包、地址越界或不支持的操作，不消耗序号。
    pub fn request(&mut self, wire: &[u8]) -> Option<Reply> {
        if self.closed || !(8..=MAX_REQUEST).contains(&wire.len()) || wire[0] != self.next {
            return None;
        }
        let (prefix, check) = wire.split_at(wire.len() - 2);
        if crc(prefix).to_be_bytes() != check || prefix[1] != b'$' {
            return None;
        }
        let next = self.next.checked_add(1)?;
        let mut decoder = frame::Decoder::new();
        let (&last, rest) = prefix[1..].split_last()?;
        for &byte in rest {
            if decoder.push(byte).is_some() {
                return None;
            }
        }
        let frame::Event::Packet(data) = decoder.push(last)? else {
            return None;
        };
        let Parsed::Packet(cmd) = packet::parse(data) else {
            return None;
        };
        let reply = match cmd {
            Packet::Breakpoint {
                insert,
                point: Point::Software,
                addr: 0x1004,
                kind: 4,
            } => {
                self.armed = insert;
                Reply::Ok
            }
            Packet::WhyHalted if self.index != 0 => {
                Reply::Stopped(0x1000 + 4 * u64::from(self.index), self.hit)
            }
            Packet::Step { addr: None } if self.index < 2 => {
                self.step();
                Reply::Stopped(0x1000 + 4 * u64::from(self.index), false)
            }
            Packet::Continue { addr: None } => {
                if self.armed && self.index == 0 {
                    self.step();
                    self.hit = true;
                    Reply::Stopped(0x1004, true)
                } else {
                    Reply::Exited(self.disconnect())
                }
            }
            Packet::Detach { pid: None } => {
                self.disconnect();
                Reply::Detached
            }
            _ => return None,
        };
        self.next = next;
        Some(reply)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn wire(seq: u8, cmd: &[u8]) -> Vec<u8> {
        let mut w = [0; MAX_REQUEST];
        w[0] = seq;
        let n = 1 + frame::encode(cmd, &mut w[1..]).unwrap();
        let mut v = w[..n].to_vec();
        v.extend(crc(&w[..n]).to_be_bytes());
        v
    }
    #[test]
    fn rejects_without_mutation() {
        assert_eq!(crc(b"123456789"), 0x29b1);
        let mut s = Session::default();
        let good = wire(0, b"s");
        for i in 0..good.len() {
            assert_eq!(s.request(&good[..i]), None);
            let mut bad = good.clone();
            bad[i] ^= 1;
            assert_eq!(s.request(&bad), None);
        }
        for cmd in [
            b"g".as_slice(),
            b"M1004,1:aa",
            b"c1000",
            b"Z0,1000,4",
            b"Z1,1004,4",
            b"sX",
        ] {
            assert_eq!(s.request(&wire(0, cmd)), None);
        }
        assert_eq!(s.request(&wire(1, b"s")), None);
        assert_eq!(s, Session::default());
        assert_eq!(s.request(&good), Some(Reply::Stopped(0x1004, false)));
        assert_eq!(s.request(&good), None);
        assert_eq!(s.request(&wire(1, b"c")), Some(Reply::Exited(3)));
    }
    #[test]
    fn disconnect_resumes_once_and_disarms() {
        let mut s = Session::default();
        assert_eq!(s.request(&wire(0, b"Z0,1004,4")), Some(Reply::Ok));
        assert_eq!(
            s.request(&wire(1, b"c")),
            Some(Reply::Stopped(0x1004, true))
        );
        assert_eq!(s.disconnect(), 3);
        assert!(!s.armed && !s.hit && s.closed);
        assert_eq!(s.disconnect(), 3);
        assert_eq!(s.request(&wire(2, b"s")), None);
    }
}
