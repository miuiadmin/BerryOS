//! Explicit Unix test session. Serial is for bsh and evidence only; GUI input
//! uses the existing RFB path and display evidence comes from QMP, not RFB.
use super::*;
use crate::commands::{connect_serial, lock_console, send_tap, vnc_endpoint};
use crate::display::vnc::VncInput;
use crate::net::Endpoint;
use crate::qmp::QmpClient;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::thread;
use std::time::{Duration, Instant};

fn remaining(deadline: Instant) -> Result<Duration> {
    deadline
        .checked_duration_since(Instant::now())
        .filter(|d| !d.is_zero())
        .ok_or_else(|| BerryError::timeout("test step timed out"))
}

/// Match smoke-desktop-steady's byte pacing: a burst can overrun the UART on
/// a contended TCG host. Never retry a partial command or infer success here.
fn send_line(uart: &mut UnixStream, line: &str, deadline: Instant) -> Result<()> {
    let gap = Duration::from_millis(20);
    require(
        remaining(deadline)? > gap * line.len() as u32,
        "UART write budget too small",
    )?;
    for byte in line.bytes() {
        remaining(deadline)?;
        uart.write_all(&[byte])?;
        thread::sleep(gap);
    }
    uart.write_all(b"\n")?;
    Ok(())
}

fn receive(
    reader: &mut BufReader<UnixStream>,
    deadline: Instant,
    mut accept: impl FnMut(String) -> bool,
) -> Result<()> {
    let mut budget = MAX_OUTPUT;
    for _ in 0..MAX_LINES {
        reader
            .get_ref()
            .set_read_timeout(Some(remaining(deadline)?))?;
        let mut line = Vec::new();
        let n = reader
            .by_ref()
            .take(budget as u64)
            .read_until(b'\n', &mut line)?;
        require(
            line.pop() == Some(b'\n'),
            "serial EOF, partial line or output limit",
        )?;
        budget -= n;
        if line.last() == Some(&b'\r') {
            line.pop();
        }
        let line =
            String::from_utf8(line).map_err(|_| BerryError::protocol("invalid UART output"))?;
        if accept(line) {
            return Ok(());
        }
    }
    Err(BerryError::protocol("serial line limit"))
}

fn boot_log(run: &Path) -> Result<String> {
    let bytes = bounded_file::read(&run.join("serial.log"), 4 << 20, "boot log")?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn tree_lines(log: &str) -> Vec<String> {
    log.split_inclusive('\n')
        .filter(|line| {
            line.contains("SEMTREE") || line.contains("SEMTARGET") || line.contains(READY)
        })
        .map(|line| {
            line.strip_suffix('\n')
                .unwrap_or("")
                .trim_end_matches('\r')
                .to_owned()
        })
        .collect()
}

struct Session {
    run: std::path::PathBuf,
    uart: BufReader<UnixStream>,
    gate: Gate,
    qmp: Option<QmpClient>,
}

impl Session {
    fn open(plan: &Plan, dir: &Path) -> Result<Self> {
        let run = dir.canonicalize()?;
        let boot = boot_log(&run)?;
        require(
            boot.matches("bsh: berry.test-plan.v1 ready").count() == 1,
            "not a test-plan build",
        )?;
        let mut uart = BufReader::new(connect_serial(&run.join("serial.sock"))?);
        uart.get_ref()
            .set_write_timeout(Some(Duration::from_secs(2)))?;
        let mut random = [0; 8];
        File::open("/dev/urandom")?.read_exact(&mut random)?;
        let nonce = format!("{:016x}", u64::from_le_bytes(random));
        // A stale serial.log (or the echo of this comment) cannot open the gate.
        let deadline = Instant::now() + Duration::from_secs(8);
        send_line(uart.get_mut(), &format!("#test-plan {nonce}"), deadline)?;
        let mut line = String::new();
        receive(&mut uart, deadline, |s| {
            line = s;
            line == format!("bsh: {SCHEMA} debug {nonce}")
        })?;
        let screen = plan
            .steps
            .iter()
            .any(|step| step.kind != Kind::Shell)
            .then(|| semantic_tap::configured_screen(&run))
            .transpose()?;
        Ok(Self {
            run,
            uart,
            gate: Gate {
                nonce,
                line,
                screen,
            },
            qmp: None,
        })
    }

    fn shot(&mut self, sample: u32, deadline: Instant) -> Result<Shot> {
        let screen = self.gate.screen()?;
        remaining(deadline)?;
        if self.qmp.is_none() {
            self.qmp = Some(QmpClient::connect(&Endpoint::Unix(
                self.run.join("qmp.sock"),
            ))?);
        }
        let path = self
            .run
            .join(format!("plan-{}-{sample}.ppm", self.gate.nonce));
        require(!path.exists(), "screen file already exists")?;
        self.qmp.as_mut().unwrap().screendump(
            path.to_str()
                .ok_or_else(|| BerryError::device("non-UTF8 run path"))?,
        )?;
        let pixels = crate::png::read_ppm(&path);
        fs::remove_file(path)?;
        let (w, h, rgb) = pixels?;
        require(
            (w, h) == screen && rgb.chunks_exact(3).any(|p| p != &rgb[..3]),
            "blank or wrong-sized screen",
        )?;
        Ok(Shot {
            sample,
            sha256: sha256_hex(&rgb),
        })
    }

    fn shell(&mut self, step: &Step, deadline: Instant, e: &mut Evidence) -> Result<()> {
        let (start, end) = envelope(&self.gate.nonce, &step.id);
        let command = step.target.as_deref().unwrap();
        let args = step.args.join(" ");
        // One validated builtin, bracketed by two fixed echo operations. A
        // character-by-character terminal echo never equals either delimiter.
        let line = format!("echo {start};{command} {args};echo {end}$?");
        send_line(self.uart.get_mut(), &line, deadline)?;
        receive(&mut self.uart, deadline, |line| {
            if e.lines.is_empty() && line != start {
                return false;
            }
            let done = line.starts_with(&end);
            e.lines.push(line);
            done
        })?;
        e.exit_code = Some(shell_output(&e.lines, &self.gate.nonce, &step.id)?.1);
        Ok(())
    }

    fn action(
        &mut self,
        step: &Step,
        tree: &Export,
        deadline: Instant,
        e: &mut Evidence,
    ) -> Result<()> {
        let screen = self.gate.screen()?;
        let node = tree.action(step, screen)?;
        let mut vnc = VncInput::connect(&vnc_endpoint(&self.run)?)?;
        require(vnc.size() == screen, "RFB geometry differs from export")?;
        // Reject late/replaced trees or a launcher already activated before this step.
        let log = boot_log(&self.run)?;
        let fresh = Export::decode(&tree_lines(&log), screen)?;
        require(
            fresh.records == tree.records
                && fresh.appdemo == tree.appdemo
                && !CLICK.iter().any(|s| log.contains(s)),
            "launcher state drift",
        )?;
        let offset = fs::metadata(self.run.join("serial.log"))?.len() as usize;
        e.target_id = Some(node.node_id);
        remaining(deadline)?;
        match step.kind {
            Kind::Tap => {
                let (x, y) = semantic_tap::plan(&tree.records, node.node_id, screen)?;
                send_tap(&mut vnc, x, y)?;
            }
            Kind::Input => {
                for key in step.text.as_ref().unwrap().bytes() {
                    remaining(deadline)?;
                    vnc.key(key.into(), true)?;
                    vnc.key(key.into(), false)?;
                }
            }
            Kind::Swipe => {
                let dir = step.args[0].as_str();
                for i in 0..=8 {
                    remaining(deadline)?;
                    let k = if matches!(dir, "left" | "up") {
                        9 - i
                    } else {
                        i + 1
                    };
                    let (u, v) = if matches!(dir, "left" | "right") {
                        (k, 5)
                    } else {
                        (5, k)
                    };
                    let x = node.x + node.w * u / 10;
                    let y = node.y + node.h * v / 10;
                    vnc.pointer(x, y, 1)?;
                    thread::sleep(Duration::from_millis(16));
                    if i == 8 {
                        vnc.pointer(x, y, 0)?;
                    }
                }
            }
            _ => unreachable!(),
        }
        // Only complete lines after the input boundary can witness an action.
        loop {
            let bytes = bounded_file::read(&self.run.join("serial.log"), 4 << 20, "serial log")?;
            require(
                bytes.len() >= offset && bytes.len() - offset <= MAX_OUTPUT,
                "serial log truncated or output limit",
            )?;
            let output = &bytes[offset..];
            if let Some(done) = output.iter().rposition(|&b| b == b'\n') {
                e.lines = std::str::from_utf8(&output[..=done])
                    .map_err(|_| BerryError::protocol("invalid serial bytes"))?
                    .lines()
                    .map(str::to_owned)
                    .collect();
                if step.kind == Kind::Tap {
                    if CLICK.iter().all(|&s| e.lines.iter().any(|line| line == s)) {
                        return Ok(());
                    }
                } else if step.assert.check(&e.lines).is_ok() {
                    return Ok(());
                }
            }
            thread::sleep(Duration::from_millis(30).min(remaining(deadline)?));
        }
    }

    fn capture(
        &mut self,
        step: &Step,
        state: &State,
        deadline: Instant,
        e: &mut Evidence,
    ) -> Result<()> {
        match step.kind {
            Kind::Tree => {
                e.lines = tree_lines(&boot_log(&self.run)?);
                e.target_id = Some(Export::decode(&e.lines, self.gate.screen()?)?.appdemo);
            }
            Kind::Shell => self.shell(step, deadline, e)?,
            Kind::Snapshot | Kind::Sleep => {
                e.frames.push(self.shot(state.sample + 1, deadline)?);
                if let Some(delay) = step.stable_delay_ms() {
                    let wait = Duration::from_millis(delay);
                    require(
                        deadline.saturating_duration_since(Instant::now()) > wait,
                        "step timeout",
                    )?;
                    thread::sleep(wait);
                    e.frames.push(self.shot(state.sample + 2, deadline)?);
                }
                e.lines = e.frames.iter().map(Shot::line).collect();
            }
            Kind::Tap | Kind::Swipe | Kind::Input => {
                e.frames.push(self.shot(state.sample + 1, deadline)?);
                state.check_screen(&e.frames[0])?;
                self.action(step, state.export()?, deadline, e)?;
                e.frames.push(self.shot(state.sample + 2, deadline)?);
            }
        }
        Ok(())
    }
}

pub(super) fn run(plan: Plan, dir: &Path) -> Result<Receipt> {
    let lock = lock_console(dir)?;
    let mut session = Session::open(&plan, dir)?;
    let gate = session.gate.clone();
    // RFB handshakes and QMP have their own transport timeouts. Bound the
    // complete step (including those calls) even for an unresponsive peer.
    let (requests, input) = std::sync::mpsc::channel::<(Step, State, Instant)>();
    let (reply, responses) = std::sync::mpsc::channel();
    thread::spawn(move || {
        let _lock = lock;
        for (step, state, deadline) in input {
            let mut e = Evidence::default();
            e.error = session
                .capture(&step, &state, deadline, &mut e)
                .err()
                .map(|error| error.message);
            if reply.send(e).is_err() {
                break;
            }
        }
    });
    evaluate(plan, gate, |step, state| {
        let start = Instant::now();
        let budget = Duration::from_millis(step.timeout_ms);
        requests
            .send((step.clone(), state.clone(), start + budget))
            .map_err(|_| BerryError::device("test console closed"))?;
        let mut e = responses.recv_timeout(budget).unwrap_or_else(|_| Evidence {
            error: Some("test step timed out or console closed".into()),
            ..Evidence::default()
        });
        e.elapsed_ms = start.elapsed().as_millis() as u64;
        Ok(e)
    })
}
