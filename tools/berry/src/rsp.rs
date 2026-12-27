//! Host-side GDB Remote Serial Protocol session support.
//!
//! `berry-rspproto::probe::Session` is the target-side state machine.  The
//! endpoint path in this module therefore uses [`crate::rsp_client::Client`]
//! (the host half), while the no-QEMU self-test starts a local target session
//! and drives it through the same client script used for a real endpoint.

use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::thread;
use std::time::Duration;

#[cfg(unix)]
use std::os::unix::net::UnixStream;

use berry_rspproto::packet::{self, Hex, Reason, StopInfo};
use berry_rspproto::probe::{ByteTransport, DebugTarget, ExecutionResult, Session, SessionState};
use berry_rspproto::{aarch64, x86_64};
use berry_trapface::debug::{DebugStopRecord, EC_BRK_AARCH64, EC_SW_STEP_LOWER};
use serde::Serialize;

use crate::commands::RspArgs;
use crate::error::{BerryError, Result};
use crate::rsp_client::Client;

const DEFAULT_TIMEOUT: Duration = Duration::from_secs(5);

/// Parsed host endpoint kind.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Endpoint {
    Unix(PathBuf),
    Tcp(String),
    Serial(PathBuf),
}

impl Endpoint {
    fn label(&self) -> String {
        match self {
            Self::Unix(path) => format!("unix:{}", path.display()),
            Self::Tcp(addr) => format!("tcp:{addr}"),
            Self::Serial(path) => format!("serial:{}", path.display()),
        }
    }
}

/// A connected byte stream for a host client or a local fake target.
enum HostStreamKind {
    #[cfg(unix)]
    Unix(UnixStream),
    Tcp(TcpStream),
    Serial(File),
}

struct HostStream {
    kind: HostStreamKind,
    eof: bool,
}

impl HostStream {
    fn connect(endpoint: Endpoint, timeout: Duration) -> Result<Self> {
        match endpoint {
            Endpoint::Unix(path) => {
                #[cfg(unix)]
                {
                    let stream = UnixStream::connect(path)
                        .map_err(|e| BerryError::device(format!("RSP Unix endpoint: {e}")))?;
                    stream
                        .set_read_timeout(Some(timeout))
                        .map_err(|e| BerryError::device(format!("RSP Unix read timeout: {e}")))?;
                    stream
                        .set_write_timeout(Some(timeout))
                        .map_err(|e| BerryError::device(format!("RSP Unix write timeout: {e}")))?;
                    Ok(Self {
                        kind: HostStreamKind::Unix(stream),
                        eof: false,
                    })
                }
                #[cfg(not(unix))]
                {
                    let _ = timeout;
                    Err(BerryError::new(2, "unix RSP endpoints require a Unix host"))
                }
            }
            Endpoint::Tcp(addr) => {
                let stream = TcpStream::connect(&addr)
                    .map_err(|e| BerryError::device(format!("RSP TCP endpoint {addr}: {e}")))?;
                stream
                    .set_read_timeout(Some(timeout))
                    .map_err(|e| BerryError::device(format!("RSP TCP read timeout: {e}")))?;
                stream
                    .set_write_timeout(Some(timeout))
                    .map_err(|e| BerryError::device(format!("RSP TCP write timeout: {e}")))?;
                Ok(Self {
                    kind: HostStreamKind::Tcp(stream),
                    eof: false,
                })
            }
            Endpoint::Serial(path) => OpenOptions::new()
                .read(true)
                .write(true)
                .open(&path)
                .map(|file| Self {
                    kind: HostStreamKind::Serial(file),
                    eof: false,
                })
                .map_err(|e| {
                    BerryError::device(format!("RSP serial endpoint {}: {e}", path.display()))
                }),
        }
    }

    fn from_tcp(stream: TcpStream, timeout: Duration) -> io::Result<Self> {
        stream.set_read_timeout(Some(timeout))?;
        stream.set_write_timeout(Some(timeout))?;
        Ok(Self {
            kind: HostStreamKind::Tcp(stream),
            eof: false,
        })
    }

    fn eof(&self) -> bool {
        self.eof
    }
}

impl Read for HostStream {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let n = match &mut self.kind {
            #[cfg(unix)]
            HostStreamKind::Unix(stream) => stream.read(out),
            HostStreamKind::Tcp(stream) => stream.read(out),
            HostStreamKind::Serial(file) => file.read(out),
        }?;
        if n == 0 {
            self.eof = true;
        }
        Ok(n)
    }
}

impl Write for HostStream {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        match &mut self.kind {
            #[cfg(unix)]
            HostStreamKind::Unix(stream) => stream.write(bytes),
            HostStreamKind::Tcp(stream) => stream.write(bytes),
            HostStreamKind::Serial(file) => file.write(bytes),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match &mut self.kind {
            #[cfg(unix)]
            HostStreamKind::Unix(stream) => stream.flush(),
            HostStreamKind::Tcp(stream) => stream.flush(),
            HostStreamKind::Serial(file) => file.flush(),
        }
    }
}

impl ByteTransport for HostStream {
    type Error = io::Error;

    fn read(&mut self, out: &mut [u8]) -> std::result::Result<usize, Self::Error> {
        Read::read(self, out)
    }

    fn write(&mut self, bytes: &[u8]) -> std::result::Result<(), Self::Error> {
        self.write_all(bytes)?;
        self.flush()
    }
}

/// Host-session receipt emitted by `berry rsp --json`.
#[derive(Debug, Serialize)]
struct HostReceipt {
    schema: &'static str,
    arch: &'static str,
    status: &'static str,
    endpoint: String,
    breakpoint: Option<u64>,
    attach: Option<HitReceipt>,
    hit: Option<HitReceipt>,
    registers: Option<RegisterReceipt>,
    steps: Vec<StepReceipt>,
    pc_monotonic: bool,
    removed: bool,
    continued: bool,
    kernel_tcg: &'static str,
    hardware_breakpoint: &'static str,
    watchpoint: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

#[derive(Debug, Serialize)]
struct HitReceipt {
    pc: u64,
    sp: u64,
    reason: &'static str,
    /// `thread:` id from the breakpoint stop reply (the target's real id).
    thread: Option<u64>,
}

#[derive(Debug, Serialize)]
struct RegisterReceipt {
    #[serde(flatten)]
    core: CoreRegisters,
    sp: u64,
    pc: u64,
    /// Exact core `g` block, without padding to the other ISA's length.
    g_block_hex: String,
}

#[derive(Debug, Serialize)]
#[serde(untagged)]
enum CoreRegisters {
    Aarch64(ArmRegisters),
    X86(std::collections::BTreeMap<&'static str, u64>),
}

#[derive(Debug, Serialize)]
struct ArmRegisters {
    x0: u64,
    x1: u64,
    x2: u64,
    x3: u64,
    x4: u64,
    x5: u64,
    x6: u64,
    x7: u64,
    cpsr: u64,
    /// x8..x30 from the same 268-byte `g` block.
    x8_x30: [u64; 23],
}

#[derive(Debug, Serialize)]
struct StepReceipt {
    pc: u64,
    g_block_hex: String,
    /// `thread:` id from the step stop reply.
    thread: Option<u64>,
}

impl HostReceipt {
    fn new(endpoint: String, breakpoint: Option<u64>) -> Self {
        Self {
            schema: "berry.rsp-host-session.v1",
            arch: "unknown",
            status: "PASS",
            endpoint,
            breakpoint,
            attach: None,
            hit: None,
            registers: None,
            steps: Vec::new(),
            pc_monotonic: true,
            removed: false,
            continued: false,
            kernel_tcg: "NOT_RUN",
            hardware_breakpoint: "NOT_PROVEN",
            watchpoint: "NOT_PROVEN",
            error: None,
        }
    }

    fn fail(&mut self, error: impl Into<String>) {
        self.status = "FAIL";
        self.error = Some(error.into());
    }
}

/// Run the host RSP script or its local no-QEMU fixture.
pub fn run(args: RspArgs) -> Result<()> {
    if args.self_test {
        if args.endpoint.is_some()
            || args.unix.is_some()
            || args.tcp.is_some()
            || args.serial.is_some()
        {
            return Err(BerryError::new(
                2,
                "--self-test cannot be combined with an RSP endpoint",
            ));
        }
        let receipt = self_test(&args.stop_cue)?;
        emit_receipt(&receipt, args.json);
        return if receipt.status == "PASS" {
            Ok(())
        } else {
            Err(BerryError::protocol(
                receipt
                    .error
                    .unwrap_or_else(|| "RSP self-test failed".to_owned()),
            ))
        };
    }

    let endpoint = endpoint_from_args(&args)?;
    let breakpoint = args.breakpoint.ok_or_else(|| {
        BerryError::new(2, "--breakpoint is required for an endpoint RSP session")
    })?;
    let label = endpoint.label();
    let stream = HostStream::connect(endpoint, args.timeout)?;
    let mut client = Client::new(stream, args.timeout);
    let receipt = run_script(
        &mut client,
        label,
        breakpoint,
        args.steps,
        args.expect_pc,
        &args.stop_cue,
        "passed",
    );
    emit_receipt(&receipt, args.json);
    if receipt.status == "PASS" {
        Ok(())
    } else {
        Err(BerryError::protocol(
            receipt
                .error
                .unwrap_or_else(|| "RSP host session failed".to_owned()),
        ))
    }
}

fn emit_receipt(receipt: &HostReceipt, as_json: bool) {
    if as_json {
        println!(
            "{}",
            serde_json::to_string(receipt).expect("RSP receipt serializes")
        );
    } else if receipt.status == "PASS" {
        println!(
            "rsp host session: PASS {} breakpoint={:#x} steps={} kernel_tcg={}",
            receipt.endpoint,
            receipt.breakpoint.unwrap_or(0),
            receipt.steps.len(),
            receipt.kernel_tcg
        );
    } else {
        eprintln!(
            "rsp host session: FAIL {}",
            receipt.error.as_deref().unwrap_or("unknown error")
        );
    }
}

fn run_script<T: Read + Write>(
    client: &mut Client<T>,
    endpoint: String,
    breakpoint: u64,
    steps: usize,
    expect_pc: Option<u64>,
    stop_cue: &str,
    kernel_tcg: &'static str,
) -> HostReceipt {
    let mut receipt = HostReceipt::new(endpoint, Some(breakpoint));
    let outcome = (|| -> Result<()> {
        client.wait_for_cue(stop_cue.as_bytes())?;
        let supported = client.request(b"qSupported:swbreak+")?;
        reject_error(&supported, "qSupported")?;

        let initial = client.request(b"?")?;
        let initial = parse_stop_reply(&initial, "initial stop")?;
        // The same RSP session negotiates the register layout and Z0 kind.
        // Legacy servers without target.xml used the ARM64 layout exclusively.
        let x86 = if supported
            .split(|&b| b == b';')
            .any(|f| f == b"qXfer:features:read+")
        {
            let xml = client.request(b"qXfer:features:read:target.xml:0,3ff")?;
            let arch = xml
                .strip_prefix(b"l")
                .and_then(|bytes| std::str::from_utf8(bytes).ok())
                .and_then(|xml| xml.split_once("<architecture>"))
                .and_then(|(_, tail)| tail.split_once("</architecture>"))
                .map(|(name, _)| name);
            match arch {
                Some(x86_64::ARCH) => true,
                Some("aarch64") => false,
                _ => return Err(BerryError::protocol("unsupported RSP target architecture")),
            }
        } else {
            false
        };
        receipt.arch = if x86 { "x86_64" } else { "aarch64" };
        let kind = if x86 { 1 } else { 4 };
        if x86
            && (initial.signal != 5
                || initial.thread.is_none()
                || initial.reason != Some(Reason::SwBreak))
        {
            return Err(BerryError::protocol("invalid AMD64 attach stop"));
        }
        let attach = read_registers(client, x86)?;
        receipt.attach = Some(HitReceipt {
            pc: attach.pc,
            sp: attach.sp,
            reason: reason_name(initial.reason),
            thread: initial.thread.map(|t| t.tid),
        });
        let expected_pc = expect_pc.unwrap_or(breakpoint);

        let insert = client.request(format!("Z0,{breakpoint:x},{kind}").as_bytes())?;
        expect_ok(&insert, "insert software breakpoint")?;

        let hit = client.request(b"c")?;
        let hit_info = parse_stop_reply(&hit, "continue stop")?;
        if x86 && (hit_info.signal != 5 || hit_info.thread != initial.thread) {
            return Err(BerryError::protocol(
                "wrong AMD64 breakpoint signal or thread",
            ));
        }
        if hit_info.reason != Some(Reason::SwBreak) {
            return Err(BerryError::protocol(format!(
                "continue stop reason was {}, expected swbreak",
                reason_name(hit_info.reason)
            )));
        }
        let hit_regs = read_registers(client, x86)?;
        let (hit_pc, hit_sp) = (hit_regs.pc, hit_regs.sp);
        if hit_pc != expected_pc {
            return Err(BerryError::protocol(format!(
                "continue pc {hit_pc:#x} did not match expected {expected_pc:#x}"
            )));
        }
        receipt.hit = Some(HitReceipt {
            pc: hit_pc,
            sp: hit_sp,
            reason: "swbreak",
            thread: hit_info.thread.map(|t| t.tid),
        });
        receipt.registers = Some(hit_regs);

        let mut previous_pc = hit_pc;
        for _ in 0..steps {
            let stopped = client.request(b"s")?;
            let step_info = parse_stop_reply(&stopped, "single-step stop")?;
            if x86
                && (step_info.signal != 5
                    || step_info.thread != initial.thread
                    || step_info.reason.is_some())
            {
                return Err(BerryError::protocol("invalid AMD64 single-step stop"));
            }
            let regs = read_registers(client, x86)?;
            let pc = regs.pc;
            if pc <= previous_pc {
                receipt.pc_monotonic = false;
                return Err(BerryError::protocol(format!(
                    "single-step pc {pc:#x} is not greater than {previous_pc:#x}"
                )));
            }
            receipt.steps.push(StepReceipt {
                pc,
                g_block_hex: regs.g_block_hex,
                thread: step_info.thread.map(|t| t.tid),
            });
            previous_pc = pc;
        }

        let remove = client.request(format!("z0,{breakpoint:x},{kind}").as_bytes())?;
        expect_ok(&remove, "remove software breakpoint")?;
        receipt.removed = true;

        // Continue is intentionally fire-and-forget: after removing the
        // breakpoint the target is running and has no stop packet to return.
        client.send(b"c")?;
        receipt.continued = true;
        Ok(())
    })();
    if let Err(error) = outcome {
        receipt.fail(error.to_string());
    } else {
        receipt.kernel_tcg = kernel_tcg;
    }
    receipt
}

fn reject_error(reply: &[u8], operation: &str) -> Result<()> {
    if reply.first() == Some(&b'E') {
        return Err(BerryError::protocol(format!(
            "{operation} target error: {}",
            String::from_utf8_lossy(reply)
        )));
    }
    Ok(())
}

fn expect_ok(reply: &[u8], operation: &str) -> Result<()> {
    reject_error(reply, operation)?;
    if reply != b"OK" {
        return Err(BerryError::protocol(format!(
            "{operation} reply was `{}`",
            String::from_utf8_lossy(reply)
        )));
    }
    Ok(())
}

fn parse_stop_reply(reply: &[u8], operation: &str) -> Result<StopInfo> {
    reject_error(reply, operation)?;
    packet::parse_stop(reply).ok_or_else(|| {
        BerryError::protocol(format!(
            "{operation} was not a valid stop reply: `{}`",
            String::from_utf8_lossy(reply)
        ))
    })
}

fn read_registers<T: Read + Write>(client: &mut Client<T>, x86: bool) -> Result<RegisterReceipt> {
    let reply = client.request(b"g")?;
    reject_error(&reply, "read registers")?;
    let hex = Hex::new(&reply).ok_or_else(|| BerryError::protocol("g reply is not hexadecimal"))?;
    let g_block_hex = String::from_utf8_lossy(&reply).into_owned();
    if x86 {
        let values = x86_64::decode(&hex.iter().collect::<Vec<_>>())
            .ok_or_else(|| BerryError::protocol("invalid AMD64 register block"))?;
        return Ok(RegisterReceipt {
            core: CoreRegisters::X86(x86_64::NAMES.into_iter().zip(values).collect()),
            pc: values[x86_64::PC],
            sp: values[x86_64::SP],
            g_block_hex,
        });
    }
    if hex.len() != aarch64::G_LEN {
        return Err(BerryError::protocol(format!(
            "g reply has {} bytes, expected {}",
            hex.len(),
            aarch64::G_LEN
        )));
    }
    let mut block = [0u8; aarch64::G_LEN];
    for (dst, src) in block.iter_mut().zip(hex.iter()) {
        *dst = src;
    }
    let get = |num| {
        aarch64::read(&block, num)
            .ok_or_else(|| BerryError::protocol("short AArch64 register block"))
    };
    let pc = get(aarch64::PC)?;
    let sp = get(aarch64::SP)?;
    Ok(RegisterReceipt {
        core: CoreRegisters::Aarch64(ArmRegisters {
            x0: get(0)?,
            x1: get(1)?,
            x2: get(2)?,
            x3: get(3)?,
            x4: get(4)?,
            x5: get(5)?,
            x6: get(6)?,
            x7: get(7)?,
            cpsr: get(aarch64::CPSR)?,
            x8_x30: core::array::from_fn(|i| get(8 + i as u32).expect("register index in range")),
        }),
        sp,
        pc,
        g_block_hex,
    })
}

fn reason_name(reason: Option<Reason>) -> &'static str {
    match reason {
        Some(Reason::SwBreak) => "swbreak",
        Some(Reason::HwBreak) => "hwbreak",
        Some(Reason::Watch { .. }) => "watch",
        None => "signal-only",
    }
}

fn endpoint_from_args(args: &RspArgs) -> Result<Endpoint> {
    let mut values = Vec::new();
    if let Some(uri) = args.endpoint.as_deref() {
        values.push(uri.to_owned());
    }
    if let Some(path) = args.unix.as_deref() {
        values.push(format!("unix:{}", path.display()));
    }
    if let Some(addr) = args.tcp.as_deref() {
        values.push(format!("tcp:{addr}"));
    }
    if let Some(path) = args.serial.as_deref() {
        values.push(format!("serial:{}", path.display()));
    }
    match values.as_slice() {
        [] => Err(BerryError::new(
            2,
            "an RSP endpoint is required (use --endpoint, --unix, --tcp, or --serial)",
        )
        .with_hint("use `berry rsp --self-test` for the no-QEMU host session check")),
        [uri] => parse_endpoint(uri),
        _ => Err(BerryError::new(
            2,
            "RSP endpoint options are mutually exclusive",
        )),
    }
}

fn parse_endpoint(uri: &str) -> Result<Endpoint> {
    let Some((scheme, raw_value)) = uri.split_once(':') else {
        return Err(BerryError::new(
            2,
            format!("invalid RSP endpoint `{uri}` (expected unix:, tcp:, or serial:)"),
        ));
    };
    let value = raw_value.strip_prefix("//").unwrap_or(raw_value);
    if value.is_empty() {
        return Err(BerryError::new(2, format!("empty RSP {scheme} endpoint")));
    }
    match scheme.to_ascii_lowercase().as_str() {
        "unix" => {
            let path = if raw_value.starts_with("///") {
                PathBuf::from(format!("/{value}"))
            } else {
                PathBuf::from(value)
            };
            Ok(Endpoint::Unix(path))
        }
        "tcp" => Ok(Endpoint::Tcp(value.to_owned())),
        "serial" | "tty" => {
            let path = if raw_value.starts_with("///") {
                PathBuf::from(format!("/{value}"))
            } else {
                PathBuf::from(value)
            };
            Ok(Endpoint::Serial(path))
        }
        _ => Err(BerryError::new(
            2,
            format!(
                "unsupported RSP endpoint scheme `{scheme}` (expected unix:, tcp:, or serial:)"
            ),
        )),
    }
}

fn self_test(stop_cue: &str) -> Result<HostReceipt> {
    let listener = TcpListener::bind("127.0.0.1:0")
        .map_err(|e| BerryError::device(format!("self-test listener: {e}")))?;
    let addr = listener
        .local_addr()
        .map_err(|e| BerryError::device(format!("self-test listener address: {e}")))?;
    let stop_cue_owned = stop_cue.to_owned();
    let server = thread::spawn(move || -> io::Result<()> {
        let (stream, _) = listener.accept()?;
        let mut transport = HostStream::from_tcp(stream, DEFAULT_TIMEOUT)?;
        let cue = format!(
            "{stop_cue_owned} kind=swbreak pc=0x1000 sp=0x80000000 cpsr=0x345 x0=0 x30=0\n"
        );
        transport.write_all(cue.as_bytes())?;
        transport.flush()?;
        let mut session = Session::default();
        let mut target = FixtureTarget::default();
        loop {
            let state = session
                .pump(&mut transport, &mut target)
                .map_err(|_| io::Error::new(io::ErrorKind::Other, "fake target transport"))?;
            if state == SessionState::Detached || transport.eof() || target.done {
                break;
            }
        }
        Ok(())
    });
    let stream = TcpStream::connect(addr)
        .map_err(|e| BerryError::device(format!("self-test client connect: {e}")))?;
    let stream = HostStream::from_tcp(stream, DEFAULT_TIMEOUT)
        .map_err(|e| BerryError::device(format!("self-test client stream: {e}")))?;
    let mut client = Client::new(stream, DEFAULT_TIMEOUT);
    let receipt = run_script(
        &mut client,
        format!("tcp:{addr}"),
        0x4000,
        3,
        None,
        stop_cue,
        "NOT_RUN",
    );
    drop(client);
    let server_result = server
        .join()
        .map_err(|_| BerryError::internal("self-test target thread panicked"))?;
    server_result.map_err(|e| BerryError::device(format!("self-test target: {e}")))?;
    Ok(receipt)
}

#[derive(Default)]
struct FixtureTarget {
    breakpoint: Option<u64>,
    pc: u64,
    sp: u64,
    restores: usize,
    done: bool,
}

impl FixtureTarget {
    fn record(&self, pc: u64, step: bool) -> [u8; DebugStopRecord::WIRE_LEN] {
        let ec = if step {
            EC_SW_STEP_LOWER
        } else {
            EC_BRK_AARCH64
        };
        let esr = u64::from(ec) << berry_trapface::EC_SHIFT;
        let record = DebugStopRecord::from_trap(pc, self.sp, esr, 0, false, [0; 8]);
        let mut bytes = [0u8; DebugStopRecord::WIRE_LEN];
        record.encode(&mut bytes);
        bytes
    }
}

impl DebugTarget for FixtureTarget {
    fn continue_thread(&mut self, _thread: packet::ThreadId, generation: u64) -> ExecutionResult {
        if let Some(addr) = self.breakpoint {
            self.pc = addr;
            ExecutionResult::Stopped {
                thread: packet::ThreadId::new(1),
                generation: generation.saturating_add(1),
                record: self.record(self.pc, false),
            }
        } else {
            self.done = true;
            ExecutionResult::Running
        }
    }

    fn step_thread(&mut self, _thread: packet::ThreadId, generation: u64) -> ExecutionResult {
        self.pc = self.pc.saturating_add(4);
        ExecutionResult::Stopped {
            thread: packet::ThreadId::new(1),
            generation: generation.saturating_add(1),
            record: self.record(self.pc, true),
        }
    }

    fn restore_execution(&mut self, _thread: packet::ThreadId, _generation: u64) {
        self.restores = self.restores.saturating_add(1);
    }

    fn insert_breakpoint(&mut self, addr: u64, kind: u64) -> bool {
        if kind != 4 || self.breakpoint.is_some() {
            return false;
        }
        self.breakpoint = Some(addr);
        true
    }

    fn remove_breakpoint(&mut self, addr: u64, kind: u64) -> bool {
        if kind != 4 || self.breakpoint != Some(addr) {
            return false;
        }
        self.breakpoint = None;
        true
    }

    fn read_registers(&mut self, out: &mut [u8; aarch64::G_LEN]) -> bool {
        out.fill(0);
        for num in 0..=30u32 {
            if !aarch64::write(out, num, 0x1000 + u64::from(num)) {
                return false;
            }
        }
        aarch64::write(out, aarch64::SP, self.sp.max(0x8000_0000));
        aarch64::write(out, aarch64::PC, self.pc);
        aarch64::write(out, aarch64::CPSR, 0x345)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn host_client_fixture_runs_breakpoint_and_steps() {
        let receipt = self_test("DEBUG stop").expect("host RSP self-test");
        assert_eq!(receipt.status, "PASS");
        assert_eq!(receipt.schema, "berry.rsp-host-session.v1");
        assert_eq!(receipt.hit.as_ref().map(|hit| hit.pc), Some(0x4000));
        assert_eq!(
            receipt.steps.iter().map(|s| s.pc).collect::<Vec<_>>(),
            vec![0x4004, 0x4008, 0x400c]
        );
        assert!(receipt.pc_monotonic && receipt.removed && receipt.continued);
    }

    #[test]
    fn client_nak_is_reported_as_failure() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let (tx, rx) = mpsc::channel();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0u8; 32];
            let _ = stream.read(&mut request);
            stream.write_all(b"-").unwrap();
            tx.send(()).unwrap();
        });
        let stream = TcpStream::connect(addr).unwrap();
        let mut client = Client::new(stream, Duration::from_secs(2));
        let err = client.request(b"?").unwrap_err();
        assert_eq!(err.code, 7);
        rx.recv().unwrap();
        server.join().unwrap();
    }

    #[test]
    fn console_hyphen_noise_is_ignored_before_reply() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0u8; 32];
            let _ = stream.read(&mut request);
            stream.write_all(b"kernel - ready\n").unwrap();
            let body = b"OK";
            let mut frame = [0u8; berry_rspproto::frame::CAP * 2 + 8];
            let len = berry_rspproto::frame::encode(body, &mut frame).unwrap();
            stream.write_all(&frame[..len]).unwrap();
        });
        let stream = TcpStream::connect(addr).unwrap();
        let mut client = Client::new(stream, Duration::from_secs(2));
        assert_eq!(client.request(b"?").unwrap(), b"OK");
        server.join().unwrap();
    }

    #[test]
    fn target_error_reply_marks_script_fail() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .write_all(b"DEBUG stop kind=swbreak pc=0x1000\n")
                .unwrap();
            let mut request = [0u8; 1024];
            for body in [b"PacketSize=400".as_slice(), b"E22".as_slice()] {
                let _ = stream.read(&mut request);
                let mut frame = [0u8; berry_rspproto::frame::CAP * 2 + 8];
                let len = berry_rspproto::frame::encode(body, &mut frame).unwrap();
                stream.write_all(&frame[..len]).unwrap();
            }
        });
        let stream = TcpStream::connect(addr).unwrap();
        let mut client = Client::new(stream, Duration::from_secs(2));
        let receipt = run_script(
            &mut client,
            format!("tcp:{addr}"),
            0x1004,
            0,
            None,
            "DEBUG stop",
            "passed",
        );
        assert_eq!(receipt.status, "FAIL");
        assert!(
            receipt
                .error
                .unwrap_or_default()
                .contains("initial stop target error")
        );
        drop(client);
        server.join().unwrap();
    }

    #[test]
    fn parse_endpoint_accepts_all_host_transport_forms() {
        assert_eq!(
            parse_endpoint("unix:///tmp/berry-rsp.sock").unwrap(),
            Endpoint::Unix(PathBuf::from("/tmp/berry-rsp.sock"))
        );
        assert_eq!(
            parse_endpoint("tcp:127.0.0.1:9000").unwrap(),
            Endpoint::Tcp("127.0.0.1:9000".to_owned())
        );
        assert_eq!(
            parse_endpoint("serial:///dev/ttyUSB0").unwrap(),
            Endpoint::Serial(PathBuf::from("/dev/ttyUSB0"))
        );
    }
}
