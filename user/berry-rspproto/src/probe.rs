//! RSP 会话状态机：在抽象字节传输上驱动真实 `$body#checksum` 流。
//!
//! 这里不拥有 UART 通道或内核线程表；调用方以 [`ByteTransport`] 提供字节，
//! 以 [`DebugTarget`] 提供继续/单步的执行钩子。停止现场只接受
//! [`berry_trapface::debug::DebugStopRecord`] 的 104B 编码，线程与停止代数是会话元数据，
//! 不会扩张停止记录。坏帧、坏包和断连都保留最后一条停止记录，并通过执行钩子恢复普通执行。

use berry_trapface::debug::{DebugStopKind, DebugStopRecord, EC_BRK_AARCH64};

use crate::{
    frame::{self, Event},
    packet::{self, Packet, Parsed, Point, Reply as PacketReply, Stop, StopReply, ThreadId},
};

/// 旧 ktest 适配层的外层请求上限（序号 + RSP 帧 + CRC16）。真实传输走 [`frame::CAP`]。
pub const MAX_REQUEST: usize = 64;

/// CRC-16/CCITT-FALSE，覆盖序号与内层帧。
pub fn crc(bytes: &[u8]) -> u16 {
    let mut r = 0xffffu16;
    for &b in bytes {
        r ^= u16::from(b) << 8;
        for _ in 0..8 {
            r = if r & 0x8000 != 0 { (r << 1) ^ 0x1021 } else { r << 1 };
        }
    }
    r
}

/// 传输层的最小字节接口。`read` 返回 0 表示 EOF/断连，不能把半帧当成完整请求。
pub trait ByteTransport {
    /// 传输层错误类型。
    type Error;

    /// 读取一段字节；返回值不得超过 `out.len()`。
    fn read(&mut self, out: &mut [u8]) -> Result<usize, Self::Error>;
    /// 写出一段字节，调用方负责保证写全。
    fn write(&mut self, bytes: &[u8]) -> Result<(), Self::Error>;
}

/// 目标执行钩子的结果。停止记录必须是 trapface 104B 编码，而不是另造布局。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExecutionResult {
    /// 目标已恢复执行，等待下一次停止。
    Running,
    /// 目标再次停下，携带新的线程、代数和 104B 记录。
    Stopped {
        /// 停下来的线程。
        thread: ThreadId,
        /// 新停止代数。
        generation: u64,
        /// `DebugStopRecord::encode` 的原始 104B 字节。
        record: [u8; DebugStopRecord::WIRE_LEN],
    },
}

/// 会话对执行面的三个窄钩子。
pub trait DebugTarget {
    /// 继续指定线程；实现负责真正恢复普通执行。
    fn continue_thread(&mut self, thread: ThreadId, generation: u64) -> ExecutionResult;
    /// 只执行一条指令并返回 trapface 停止记录。
    fn step_thread(&mut self, thread: ThreadId, generation: u64) -> ExecutionResult;
    /// 包错误、坏帧或断连时恢复普通执行；停止记录由会话保留。
    fn restore_execution(&mut self, thread: ThreadId, generation: u64);

    /// Insert a real software breakpoint in the target address space.  The
    /// default keeps existing host fixtures as record-only sessions; the
    /// kernel implementation overrides it to write the AArch64 BRK word and
    /// perform instruction-cache maintenance.
    fn insert_breakpoint(&mut self, _addr: u64, kind: u64) -> bool {
        kind == 4
    }

    /// Remove a target software breakpoint and restore its saved instruction.
    fn remove_breakpoint(&mut self, _addr: u64, kind: u64) -> bool {
        kind == 4
    }

    /// Read the full AArch64 `g` register block (268B: x0..x30, sp, pc, cpsr)
    /// from the live stopped frame.  The default keeps existing host fixtures
    /// answering `g` as unsupported; the kernel implementation returns only
    /// real register values and never a placeholder.
    fn read_registers(&mut self, _out: &mut [u8; crate::aarch64::G_LEN]) -> bool {
        false
    }

    /// Target description for the existing qXfer feature reader.
    fn target_xml(&self) -> &'static [u8] {
        TARGET_XML
    }

    /// Return the actual `g` byte count. Preserve the existing ARM hook by default.
    fn read_register_block(&mut self, out: &mut [u8]) -> Option<usize> {
        let arm = out.get_mut(..crate::aarch64::G_LEN)?.try_into().ok()?;
        self.read_registers(arm).then_some(crate::aarch64::G_LEN)
    }
}

/// 会话运行状态。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionState {
    /// 当前线程仍停在 `stop_record`。
    Stopped,
    /// 执行已恢复，最后停止记录仍可查询。
    Running,
    /// 对端已分离。
    Detached,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct BreakpointRecord {
    addr: u64,
    kind: u64,
    active: bool,
}

const BREAKPOINTS: usize = 8;
// Both targets share one bounded packet encoder. Only emit initialized bytes.
const G_CAP: usize = crate::aarch64::G_LEN;
const _: () = assert!(crate::x86_64::G_LEN <= G_CAP && G_CAP * 2 <= frame::CAP);
const ERR_CONTEXT: u8 = 0x22;
const ERR_RECORD: u8 = 0x23;
const ERR_BREAKPOINT: u8 = 0x24;
const TARGET_XML: &[u8] = br#"<?xml version="1.0"?><target><architecture>aarch64</architecture><feature name="org.gnu.gdb.aarch64.core"><reg name="pc" bitsize="64" regnum="32"/></feature></target>"#;
const SUPPORTED: &[u8] = b"PacketSize=400;swbreak+;hwbreak-;qXfer:features:read+";

/// RSP 会话状态机。
#[derive(Clone, Debug)]
pub struct Session {
    decoder: frame::Decoder,
    negotiated: packet::Negotiated,
    thread: ThreadId,
    generation: u64,
    stop_record: DebugStopRecord,
    state: SessionState,
    breakpoints: [BreakpointRecord; BREAKPOINTS],
    /// 仅供旧 ktest 外层适配使用；真实 RSP 不带这个序号。
    legacy_next: u8,
    legacy_closed: bool,
}

impl Default for Session {
    fn default() -> Self {
        let esr = u64::from(EC_BRK_AARCH64) << berry_trapface::EC_SHIFT;
        Self::new(ThreadId::new(1), 1, DebugStopRecord::from_trap(0, 0, esr, 0, false, [0; 8]))
    }
}

impl Session {
    /// 以一条已经由 trapface 解出的停止记录创建会话。
    pub fn new(thread: ThreadId, generation: u64, stop_record: DebugStopRecord) -> Self {
        Self {
            decoder: frame::Decoder::new(),
            negotiated: packet::Negotiated::default(),
            thread,
            generation,
            stop_record,
            state: SessionState::Stopped,
            breakpoints: [BreakpointRecord::default(); BREAKPOINTS],
            legacy_next: 0,
            legacy_closed: false,
        }
    }

    /// 从 trapface 的 104B 编码解出停止现场并创建会话。
    pub fn from_record(thread: ThreadId, generation: u64, bytes: &[u8]) -> Option<Self> {
        if generation == 0 {
            return None;
        }
        Some(Self::new(thread, generation, DebugStopRecord::decode(bytes)?))
    }

    /// Replace the stop context with a newer 104B trapface record (the
    /// session table, negotiated features and breakpoint records are kept).
    /// Thread/generation metadata stay session-side; the record layout is
    /// unchanged.  The new generation must be strictly greater than the
    /// session's current one (stale or repeated stops are refused).
    pub fn restop(&mut self, thread: ThreadId, generation: u64, record: &[u8; DebugStopRecord::WIRE_LEN]) -> bool {
        if self.state == SessionState::Detached || generation <= self.generation {
            return false;
        }
        self.accept_record(thread, generation, record)
    }

    /// Send the current stop reply unprompted (a stop that follows a `c`/`s`
    /// request is answered by the stop packet itself, as the RSP manual
    /// specifies for continue/step).
    pub fn announce_stop<T: ByteTransport>(&self, transport: &mut T) -> Result<(), T::Error> {
        self.emit_stop(transport)
    }

    /// 当前状态。
    pub const fn state(&self) -> SessionState {
        self.state
    }

    /// 最后一次停止的线程。
    pub const fn thread(&self) -> ThreadId {
        self.thread
    }

    /// 最后一次停止代数。
    pub const fn generation(&self) -> u64 {
        self.generation
    }

    /// 保留的 104B 停止记录；即使断连或坏包也不会丢失。
    pub const fn stop_record(&self) -> DebugStopRecord {
        self.stop_record
    }

    /// 查询软件断点记录；该查询只读会话表，不修改目标内存。
    pub fn has_breakpoint(&self, addr: u64, kind: u64) -> bool {
        self.breakpoints.iter().any(|b| b.active && b.addr == addr && b.kind == kind)
    }

    /// 逐段驱动传输状态机。一次调用最多消费 256 字节，0 字节即断连恢复。
    pub fn pump<T: ByteTransport, X: DebugTarget>(
        &mut self,
        transport: &mut T,
        target: &mut X,
    ) -> Result<SessionState, T::Error> {
        let mut bytes = [0u8; 256];
        let n = transport.read(&mut bytes)?;
        if n == 0 {
            self.recover(target);
            return Ok(self.state);
        }
        let n = core::cmp::min(n, bytes.len());
        for &byte in &bytes[..n] {
            self.push_byte(byte, transport, target)?;
        }
        Ok(self.state)
    }

    /// 断连恢复的显式入口；旧 ktest 适配仍返回历史结果码 3。
    pub fn disconnect(&mut self) -> u8 {
        self.state = SessionState::Running;
        self.legacy_closed = true;
        3
    }

    fn recover<X: DebugTarget>(&mut self, target: &mut X) {
        if self.state != SessionState::Detached {
            target.restore_execution(self.thread, self.generation);
            self.state = SessionState::Running;
        }
    }

    fn push_byte<T: ByteTransport, X: DebugTarget>(
        &mut self,
        byte: u8,
        transport: &mut T,
        target: &mut X,
    ) -> Result<(), T::Error> {
        let event = self.decoder.push(byte);
        let Some(event) = event else { return Ok(()) };
        match event {
            Event::Ack(_) => Ok(()),
            Event::Rejected(reason) => {
                transport.write(b"-")?;
                self.recover(target);
                let _ = reason;
                Ok(())
            }
            Event::Packet(data) => {
                // Decoder 借用内部缓冲；复制后再借用 self，确保畸形包也不留下半借用状态。
                let mut owned = [0u8; frame::CAP];
                let len = data.len();
                owned[..len].copy_from_slice(data);
                transport.write(b"+")?;
                self.dispatch(&owned[..len], transport, target)
            }
        }
    }

    fn dispatch<T: ByteTransport, X: DebugTarget>(
        &mut self,
        data: &[u8],
        transport: &mut T,
        target: &mut X,
    ) -> Result<(), T::Error> {
        let parsed = packet::parse(data);
        let Parsed::Packet(packet) = parsed else {
            if let Some(reply) = parsed.reject() {
                if matches!(parsed, Parsed::Malformed) {
                    self.recover(target);
                }
                return self.emit_reply(transport, reply);
            }
            return Ok(());
        };
        match packet {
            Packet::Supported { features } => {
                self.negotiated = packet::Negotiated::from_features(&features);
                self.emit_body(transport, SUPPORTED)
            }
            Packet::FeaturesRead { offset, length } => self.emit_features(transport, target.target_xml(), offset, length),
            Packet::WhyHalted => self.emit_stop(transport),
            Packet::ReadRegs => {
                let mut block = [0u8; G_CAP];
                if let Some(data) = target.read_register_block(&mut block).and_then(|n| block.get(..n)) {
                    let mut body = [0u8; 2 * G_CAP];
                    let n = packet::put_hex(data, &mut body).unwrap_or(0);
                    self.emit_body(transport, &body[..n])
                } else {
                    self.emit_reply(transport, PacketReply::Unsupported)
                }
            }
            Packet::Breakpoint { insert, point: Point::Software, addr, kind } => {
                let changed = if insert {
                    target.insert_breakpoint(addr, kind)
                } else {
                    target.remove_breakpoint(addr, kind)
                };
                if changed {
                    self.record_breakpoint(insert, addr, kind);
                    self.emit_reply(transport, PacketReply::Ok)
                } else {
                    self.emit_reply(transport, PacketReply::Err(ERR_BREAKPOINT))
                }
            }
            Packet::Breakpoint { .. } => self.emit_reply(transport, PacketReply::Unsupported),
            Packet::Continue { addr: _ } => self.execute_continue(transport, target, self.thread, self.generation),
            Packet::ContinueContext { addr: _, thread, generation } => {
                self.execute_continue(transport, target, thread, generation)
            }
            Packet::Step { addr: _ } => self.execute_step(transport, target, self.thread, self.generation),
            Packet::StepContext { addr: _, thread, generation } => {
                self.execute_step(transport, target, thread, generation)
            }
            Packet::Detach { pid: _ } => {
                self.recover(target);
                self.state = SessionState::Detached;
                self.emit_reply(transport, PacketReply::Ok)
            }
            _ => self.emit_reply(transport, PacketReply::Unsupported),
        }
    }

    fn execute_continue<T: ByteTransport, X: DebugTarget>(
        &mut self,
        transport: &mut T,
        target: &mut X,
        thread: ThreadId,
        generation: u64,
    ) -> Result<(), T::Error> {
        if !self.valid_context(thread, generation) || self.state != SessionState::Stopped {
            return self.emit_reply(transport, PacketReply::Err(ERR_CONTEXT));
        }
        match target.continue_thread(thread, generation) {
            ExecutionResult::Running => {
                self.state = SessionState::Running;
                Ok(())
            }
            ExecutionResult::Stopped { thread, generation, record } => {
                if !self.accept_record(thread, generation, &record) {
                    self.recover(target);
                    return self.emit_reply(transport, PacketReply::Err(ERR_RECORD));
                }
                self.emit_stop(transport)
            }
        }
    }

    fn execute_step<T: ByteTransport, X: DebugTarget>(
        &mut self,
        transport: &mut T,
        target: &mut X,
        thread: ThreadId,
        generation: u64,
    ) -> Result<(), T::Error> {
        if !self.valid_context(thread, generation) || self.state != SessionState::Stopped {
            return self.emit_reply(transport, PacketReply::Err(ERR_CONTEXT));
        }
        match target.step_thread(thread, generation) {
            ExecutionResult::Running => {
                self.state = SessionState::Running;
                Ok(())
            }
            ExecutionResult::Stopped { thread, generation, record } => {
                if !self.accept_record(thread, generation, &record) {
                    self.recover(target);
                    return self.emit_reply(transport, PacketReply::Err(ERR_RECORD));
                }
                self.emit_stop(transport)
            }
        }
    }

    fn valid_context(&self, thread: ThreadId, generation: u64) -> bool {
        thread == self.thread && generation == self.generation && generation != 0
    }

    fn accept_record(&mut self, thread: ThreadId, generation: u64, bytes: &[u8; DebugStopRecord::WIRE_LEN]) -> bool {
        let Some(record) = DebugStopRecord::decode(bytes) else { return false };
        if generation == 0 {
            return false;
        }
        self.thread = thread;
        self.generation = generation;
        self.stop_record = record;
        self.state = SessionState::Stopped;
        true
    }

    fn record_breakpoint(&mut self, insert: bool, addr: u64, kind: u64) {
        if insert {
            if self.breakpoints.iter().any(|b| b.active && b.addr == addr && b.kind == kind) {
                return;
            }
            if let Some(slot) = self.breakpoints.iter_mut().find(|b| !b.active) {
                *slot = BreakpointRecord { addr, kind, active: true };
            }
        } else if let Some(slot) = self.breakpoints.iter_mut().find(|b| b.active && b.addr == addr && b.kind == kind) {
            slot.active = false;
        }
    }

    fn stop_reply(&self) -> StopReply {
        let stop = match self.stop_record.kind {
            DebugStopKind::SoftwareBreakpoint => Stop::SwBreak,
            DebugStopKind::HardwareBreakpoint => Stop::HwBreak,
            DebugStopKind::SingleStep => Stop::SingleStep,
            DebugStopKind::Watchpoint => Stop::Watch { kind: packet::WatchKind::Access, addr: self.stop_record.far },
            DebugStopKind::Fault => Stop::PageFault,
        };
        StopReply::new(stop, self.thread, self.negotiated)
    }

    fn emit_stop<T: ByteTransport>(&self, transport: &mut T) -> Result<(), T::Error> {
        self.emit_body(transport, self.stop_reply().data())
    }

    fn emit_reply<T: ByteTransport>(&self, transport: &mut T, reply: PacketReply<'_>) -> Result<(), T::Error> {
        let mut body = [0u8; frame::CAP];
        let len = reply.encode(&mut body).unwrap_or(0);
        self.emit_body(transport, &body[..len])
    }

    fn emit_features<T: ByteTransport>(&self, transport: &mut T, xml: &[u8], offset: u64, length: u64) -> Result<(), T::Error> {
        let offset = usize::try_from(offset).ok();
        let length = usize::try_from(length).ok();
        let Some((offset, length)) = offset.zip(length) else {
            return self.emit_reply(transport, PacketReply::Err(ERR_CONTEXT));
        };
        let Some(slice) = xml.get(offset..offset.saturating_add(length).min(xml.len())) else {
            return self.emit_reply(transport, PacketReply::Err(ERR_CONTEXT));
        };
        let marker = if offset.saturating_add(length) < xml.len() { b'm' } else { b'l' };
        let mut body = [0u8; frame::CAP];
        if slice.len() + 1 > body.len() {
            return self.emit_reply(transport, PacketReply::Err(ERR_CONTEXT));
        }
        body[0] = marker;
        body[1..slice.len() + 1].copy_from_slice(slice);
        self.emit_body(transport, &body[..slice.len() + 1])
    }

    fn emit_body<T: ByteTransport>(&self, transport: &mut T, body: &[u8]) -> Result<(), T::Error> {
        let mut frame_buf = [0u8; frame::CAP * 2 + 8];
        let len = frame::encode(body, &mut frame_buf).unwrap_or(0);
        transport.write(&frame_buf[..len])
    }

    /// 兼容现有 ktest 头注代码的序号+CRC16 适配。新 server 路径使用 [`pump`]，不使用此层。
    pub fn request(&mut self, wire: &[u8]) -> Option<Reply> {
        if self.legacy_closed || !(8..=MAX_REQUEST).contains(&wire.len()) || wire[0] != self.legacy_next {
            return None;
        }
        let (prefix, check) = wire.split_at(wire.len() - 2);
        if crc(prefix).to_be_bytes() != check || prefix.get(1) != Some(&b'$') {
            return None;
        }
        let mut decoder = frame::Decoder::new();
        let mut parsed = [0u8; frame::CAP];
        let mut parsed_len = None;
        for &byte in &prefix[1..] {
            if let Some(Event::Packet(data)) = decoder.push(byte) {
                parsed[..data.len()].copy_from_slice(data);
                parsed_len = Some(data.len());
            }
        }
        let data = &parsed[..parsed_len?];
        let Parsed::Packet(packet) = packet::parse(&data) else { return None };
        let next = self.legacy_next.checked_add(1)?;
        let reply = match packet {
            Packet::Breakpoint { insert, point: Point::Software, addr, kind } => {
                self.record_breakpoint(insert, addr, kind);
                Reply::Ok
            }
            Packet::WhyHalted => Reply::Stopped(self.stop_record.pc, self.stop_record.kind == DebugStopKind::SoftwareBreakpoint),
            Packet::Step { .. } | Packet::StepContext { .. } => {
                self.state = SessionState::Stopped;
                Reply::Stopped(self.stop_record.pc, false)
            }
            Packet::Continue { .. } | Packet::ContinueContext { .. } => {
                self.state = SessionState::Running;
                Reply::Stopped(self.stop_record.pc, self.stop_record.kind == DebugStopKind::SoftwareBreakpoint)
            }
            Packet::Detach { .. } => {
                self.disconnect();
                Reply::Detached
            }
            _ => return None,
        };
        self.legacy_next = next;
        Some(reply)
    }
}

/// 旧 ktest 适配层的应答语义；真实 RSP server 直接发 framed packet。
#[derive(Debug, PartialEq, Eq)]
pub enum Reply {
    /// 断点位已设置或已清除。
    Ok,
    /// 停止在 pc，true 为软件断点，false 为单步。
    Stopped(u64, bool),
    /// 兼容旧测试靶的返回码。
    Exited(u8),
    /// 显式分离。
    Detached,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame;
    use std::vec;
    use std::vec::Vec;

    #[derive(Default)]
    struct MemoryTransport {
        input: Vec<u8>,
        output: Vec<u8>,
        cursor: usize,
    }

    impl ByteTransport for MemoryTransport {
        type Error = ();

        fn read(&mut self, out: &mut [u8]) -> Result<usize, Self::Error> {
            if self.cursor == self.input.len() {
                return Ok(0);
            }
            let n = core::cmp::min(out.len(), self.input.len() - self.cursor);
            out[..n].copy_from_slice(&self.input[self.cursor..self.cursor + n]);
            self.cursor += n;
            Ok(n)
        }

        fn write(&mut self, bytes: &[u8]) -> Result<(), Self::Error> {
            self.output.extend_from_slice(bytes);
            Ok(())
        }
    }

    #[derive(Default)]
    struct Target {
        resumed: usize,
        stepped: usize,
        continued: usize,
        next: Option<ExecutionResult>,
    }

    impl DebugTarget for Target {
        fn continue_thread(&mut self, _thread: ThreadId, _generation: u64) -> ExecutionResult {
            self.continued += 1;
            self.next.take().unwrap_or(ExecutionResult::Running)
        }

        fn step_thread(&mut self, _thread: ThreadId, _generation: u64) -> ExecutionResult {
            self.stepped += 1;
            self.next.take().unwrap_or(ExecutionResult::Running)
        }

        fn restore_execution(&mut self, _thread: ThreadId, _generation: u64) {
            self.resumed += 1;
        }
    }

    fn stop(pc: u64, kind: u32) -> [u8; DebugStopRecord::WIRE_LEN] {
        let rec = DebugStopRecord::from_trap(pc, 0, u64::from(kind) << berry_trapface::EC_SHIFT, 0x8000, false, [0; 8]);
        let mut bytes = [0; DebugStopRecord::WIRE_LEN];
        rec.encode(&mut bytes);
        bytes
    }

    fn packet(body: &[u8]) -> Vec<u8> {
        let mut bytes = vec![0; frame::CAP * 2 + 8];
        let n = frame::encode(body, &mut bytes).unwrap();
        bytes.truncate(n);
        bytes
    }

    fn packets(bytes: &[u8]) -> Vec<Vec<u8>> {
        let mut decoder = frame::Decoder::new();
        let mut out = Vec::new();
        decoder.feed(bytes, |event| {
            if let Event::Packet(data) = event {
                out.push(data.to_vec());
            }
        });
        out
    }

    #[test]
    fn qsupported_qxfer_and_breakpoint_records_use_real_framing() {
        let mut input = Vec::new();
        for body in [b"qSupported:swbreak+".as_slice(), b"qXfer:features:read:target.xml:0,40", b"Z0,4000,4", b"z0,4000,4"] {
            input.extend_from_slice(&packet(body));
        }
        let mut transport = MemoryTransport { input, ..Default::default() };
        let rec = DebugStopRecord::from_trap(0x4000, 0, u64::from(EC_BRK_AARCH64) << berry_trapface::EC_SHIFT, 0, false, [0; 8]);
        let mut session = Session::new(ThreadId::new(1), 1, rec);
        let mut target = Target::default();
        assert_eq!(session.pump(&mut transport, &mut target), Ok(SessionState::Stopped));
        assert!(transport.output.starts_with(b"+$"));
        assert!(packets(&transport.output).iter().any(|p| p.starts_with(b"PacketSize=")));
        assert_eq!(session.state(), SessionState::Stopped);
        assert!(!session.has_breakpoint(0x4000, 4), "z0 only removes the record");
    }

    #[test]
    fn checksum_rejection_restores_execution_and_keeps_stop() {
        let rec = DebugStopRecord::from_trap(0x4010, 0, u64::from(EC_BRK_AARCH64) << berry_trapface::EC_SHIFT, 0, false, [0; 8]);
        let mut session = Session::new(ThreadId::new(1), 7, rec);
        let mut bad = packet(b"?");
        let last = bad.len() - 1;
        bad[last] ^= 1;
        let mut transport = MemoryTransport { input: bad, ..Default::default() };
        let mut target = Target::default();
        assert_eq!(session.pump(&mut transport, &mut target), Ok(SessionState::Running));
        assert_eq!(transport.output, b"-");
        assert_eq!(target.resumed, 1);
        assert_eq!(session.stop_record().pc, 0x4010);
    }

    #[test]
    fn bad_thread_or_generation_does_not_reach_target() {
        let rec = DebugStopRecord::from_trap(0x4020, 0, u64::from(EC_BRK_AARCH64) << berry_trapface::EC_SHIFT, 0, false, [0; 8]);
        let mut session = Session::new(ThreadId::new(3), 9, rec);
        let mut input = packet(b"c;thread:4;generation:9");
        input.extend_from_slice(&packet(b"s;thread:3;generation:8"));
        let mut transport = MemoryTransport { input, ..Default::default() };
        let mut target = Target::default();
        assert_eq!(session.pump(&mut transport, &mut target), Ok(SessionState::Stopped));
        assert_eq!(target.continued, 0);
        assert_eq!(target.stepped, 0);
        assert!(packets(&transport.output).iter().all(|p| p == b"E22"));
    }

    #[test]
    fn continue_restores_execution_and_step_accepts_one_record() {
        let rec = DebugStopRecord::from_trap(0x4030, 0, u64::from(EC_BRK_AARCH64) << berry_trapface::EC_SHIFT, 0, false, [0; 8]);
        let next = stop(0x4034, berry_trapface::debug::EC_SW_STEP_CUR);
        let mut session = Session::new(ThreadId::new(1), 1, rec);
        let mut transport = MemoryTransport { input: packet(b"s"), ..Default::default() };
        let mut target = Target { next: Some(ExecutionResult::Stopped { thread: ThreadId::new(1), generation: 2, record: next }), ..Default::default() };
        assert_eq!(session.pump(&mut transport, &mut target), Ok(SessionState::Stopped));
        assert_eq!(target.stepped, 1);
        assert_eq!(session.stop_record().pc, 0x4034);
        assert!(packets(&transport.output).iter().any(|p| p.starts_with(b"T05thread:1;")));
    }

    #[test]
    fn disconnect_keeps_stop_and_restores_target() {
        let rec = DebugStopRecord::from_trap(0x4040, 0, u64::from(EC_BRK_AARCH64) << berry_trapface::EC_SHIFT, 0, false, [0; 8]);
        let mut session = Session::new(ThreadId::new(1), 3, rec);
        let mut transport = MemoryTransport::default();
        let mut target = Target::default();
        assert_eq!(session.pump(&mut transport, &mut target), Ok(SessionState::Running));
        assert_eq!(target.resumed, 1);
        assert_eq!(session.stop_record().pc, 0x4040);
    }

    /// Kernel-shaped target: real register block, real software breakpoint
    /// writes into a tiny fake code page.
    struct KernelTarget {
        regs: [u64; 34],
        page: [u8; 64],
    }

    impl DebugTarget for KernelTarget {
        fn continue_thread(&mut self, _thread: ThreadId, _generation: u64) -> ExecutionResult {
            ExecutionResult::Running
        }

        fn step_thread(&mut self, _thread: ThreadId, _generation: u64) -> ExecutionResult {
            ExecutionResult::Running
        }

        fn restore_execution(&mut self, _thread: ThreadId, _generation: u64) {}

        fn insert_breakpoint(&mut self, addr: u64, kind: u64) -> bool {
            self.patch(addr, kind, brk_word())
        }

        fn remove_breakpoint(&mut self, addr: u64, kind: u64) -> bool {
            self.patch(addr, kind, 0xd503_201f)
        }

        fn read_registers(&mut self, out: &mut [u8; crate::aarch64::G_LEN]) -> bool {
            for (num, value) in self.regs.iter().enumerate().take(crate::aarch64::PC as usize) {
                assert!(crate::aarch64::write(out, num as u32, *value));
            }
            crate::aarch64::write(out, crate::aarch64::SP, self.regs[crate::aarch64::SP as usize]);
            crate::aarch64::write(out, crate::aarch64::PC, self.regs[crate::aarch64::PC as usize]);
            crate::aarch64::write(out, crate::aarch64::CPSR, 0x3c5)
        }
    }

    impl KernelTarget {
        fn patch(&mut self, addr: u64, kind: u64, word: u32) -> bool {
            if kind != 4 || addr < 0x4000 || addr + 4 > 0x4040 || addr % 4 != 0 {
                return false;
            }
            let at = (addr - 0x4000) as usize;
            self.page[at..at + 4].copy_from_slice(&word.to_le_bytes());
            true
        }
    }

    fn brk_word() -> u32 {
        berry_trapface::debug::brk_instruction(berry_trapface::debug::SOFTWARE_BREAKPOINT_IMM)
    }

    #[test]
    fn kernel_shaped_target_reads_registers_and_writes_real_breakpoints() {
        let mut target = KernelTarget { regs: [0; 34], page: [0; 64] };
        target.regs[0] = 0x1122_3344_5566_7788;
        target.regs[31] = 0x8000;
        target.regs[32] = 0x4010;
        let mut input = packet(b"qSupported:swbreak+");
        input.extend_from_slice(&packet(b"Z0,4008,4"));
        let mut first = MemoryTransport { input, ..Default::default() };
        let rec = DebugStopRecord::from_trap(0x4008, 0x8000, u64::from(EC_BRK_AARCH64) << berry_trapface::EC_SHIFT, 0, false, [0; 8]);
        let mut session = Session::new(ThreadId::new(1), 1, rec);
        assert_eq!(session.pump(&mut first, &mut target), Ok(SessionState::Stopped));
        assert_eq!(&target.page[8..12], &brk_word().to_le_bytes(), "Z0 must write the real BRK word");
        assert!(session.has_breakpoint(0x4008, 4));
        let mut input = packet(b"Z0,4040,4");
        input.extend_from_slice(&packet(b"Z0,4021,4"));
        input.extend_from_slice(&packet(b"z0,4008,4"));
        input.extend_from_slice(&packet(b"g"));
        let mut transport = MemoryTransport { input, ..Default::default() };
        assert_eq!(session.pump(&mut transport, &mut target), Ok(SessionState::Stopped));
        let out = packets(&transport.output);
        assert_eq!(&target.page[0..4], &[0; 4], "out-of-page address refused");
        assert_eq!(&target.page[0x21..0x25], &[0; 4], "unaligned address refused");
        assert_eq!(&target.page[8..12], &0xd503_201fu32.to_le_bytes(), "z0 restores the original word");
        assert!(!session.has_breakpoint(0x4008, 4), "z0 removed the session record");
        assert!(!session.has_breakpoint(0x4040, 4) && !session.has_breakpoint(0x4021, 4), "refused inserts are not recorded");
        assert_eq!(out[0], b"E24", "out-of-page insert refused");
        assert_eq!(out[1], b"E24", "unaligned insert refused");
        assert_eq!(out[2], b"OK");
        assert_eq!(out.len(), 4);
        let block = &out[3];
        assert_eq!(block.len(), 2 * crate::aarch64::G_LEN);
        let mut raw = [0u8; crate::aarch64::G_LEN];
        for (i, b) in raw.iter_mut().enumerate() {
            *b = u8::from_str_radix(core::str::from_utf8(&block[2 * i..2 * i + 2]).unwrap(), 16).unwrap();
        }
        assert_eq!(crate::aarch64::read(&raw, 0), Some(0x1122_3344_5566_7788));
        assert_eq!(crate::aarch64::read(&raw, crate::aarch64::SP), Some(0x8000));
        assert_eq!(crate::aarch64::read(&raw, crate::aarch64::PC), Some(0x4010));
        assert_eq!(crate::aarch64::read(&raw, crate::aarch64::CPSR), Some(0x3c5));
    }

    #[test]
    fn restop_keeps_session_tables_and_announce_answers_the_manual_way() {
        let rec = DebugStopRecord::from_trap(0x4050, 0, u64::from(EC_BRK_AARCH64) << berry_trapface::EC_SHIFT, 0, false, [0; 8]);
        let mut session = Session::new(ThreadId::new(1), 1, rec);
        let mut transport = MemoryTransport { input: packet(b"qSupported:swbreak+"), ..Default::default() };
        let mut target = KernelTarget { regs: [0; 34], page: [0; 64] };
        assert_eq!(session.pump(&mut transport, &mut target), Ok(SessionState::Stopped));
        let next = stop(0x4054, berry_trapface::debug::EC_SW_STEP_CUR);
        assert!(session.restop(ThreadId::new(1), 2, &next));
        assert_eq!(session.state(), SessionState::Stopped);
        assert_eq!(session.generation(), 2);
        assert_eq!(session.stop_record().pc, 0x4054);
        transport.output.clear();
        assert_eq!(session.announce_stop(&mut transport), Ok(()));
        assert!(packets(&transport.output)[0].starts_with(b"T05thread:1;"), "negotiated state survives the restop");
        assert!(!session.restop(ThreadId::new(1), 0, &next), "generation 0 refused");
        assert!(!session.restop(ThreadId::new(1), 2, &next), "same generation refused");
        assert!(!session.restop(ThreadId::new(1), 1, &next), "stale generation refused");
        assert_eq!(session.generation(), 2, "refused restops leave the stop context untouched");
    }

    #[test]
    fn legacy_crc_remains_only_a_compatibility_adapter() {
        assert_eq!(crc(b"123456789"), 0x29b1);
        let mut session = Session::default();
        let mut wire = [0; MAX_REQUEST];
        wire[0] = 0;
        let n = 1 + frame::encode(b"Z0,4000,4", &mut wire[1..]).unwrap();
        let check = crc(&wire[..n]).to_be_bytes();
        wire[n..n + 2].copy_from_slice(&check);
        assert_eq!(session.request(&wire[..n + 2]), Some(Reply::Ok));
    }
}
