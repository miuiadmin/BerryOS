//! Unified, offline crash receipt adapters.
//!
//! The guest UART formats and the CBOX ledger are deliberately left alone.  This
//! module only consumes their bytes on the host and emits the versioned
//! `berry.crash-receipt.v1` JSONL record.  A receipt is a complete event: the
//! parser builds it in memory and validates the whole input before anything is
//! written to stdout, so a truncated or mixed stream can never produce a
//! partial success report.

use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{BerryError, Result};
use crate::symbolize;

const SCHEMA: &str = "berry.crash-receipt.v1";
const SHA256_HEX_LEN: usize = 64;

/// AArch64 EC values accepted by the trapface vocabulary.  Values outside this
/// set are intentionally red: `EcKind::Other` is a diagnostic fall-through, not
/// a crash-receipt contract.
const AARCH_ECS: &[u32] = &[
    0x00, 0x07, 0x0d, 0x15, 0x20, 0x21, 0x22, 0x24, 0x25, 0x26, 0x2f, 0x3c,
];
const DEBUG_ECS: &[u32] = &[0x30, 0x31, 0x32, 0x33, 0x34, 0x35, 0x3c];

#[derive(Debug, Clone, Default)]
pub struct Meta {
    pub arch: Option<String>,
    pub boot_id: Option<String>,
    pub commit: Option<String>,
    pub task: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Fault {
    pub esr: Option<String>,
    pub cr2: Option<String>,
    pub far: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MappingWalk {
    pub tag: String,
    pub va: Option<String>,
    pub e1: Option<String>,
    pub e2: Option<String>,
    pub leaf: Option<String>,
    pub pa: Option<String>,
    pub mem: Vec<String>,
    pub va_words: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Mapping {
    pub status: String,
    pub source: String,
    /// This is deliberately always false.  The exnsite instrument is a useful
    /// snapshot, not proof of a complete page-table walk.
    pub complete: bool,
    pub ttbr0: Option<String>,
    pub asid: Option<String>,
    pub task_ttbr0: Option<String>,
    pub task_asid: Option<String>,
    pub walks: Vec<MappingWalk>,
    pub digest: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Symbols {
    pub status: String,
    pub source: Option<String>,
    pub name: Option<String>,
    pub offset: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Receipt {
    pub schema: String,
    pub arch: String,
    pub boot_id: String,
    pub commit: String,
    pub task: String,
    pub kind: String,
    pub vector: Option<u32>,
    pub ec: Option<u32>,
    pub pc: String,
    pub sp: String,
    pub fault: Fault,
    pub registers: BTreeMap<String, String>,
    pub raw_sha256: String,
    pub mapping: Mapping,
    pub status: String,
    pub symbols: Symbols,
}

#[derive(Debug, Clone)]
struct ParsedEvent {
    arch: String,
    boot_id: String,
    task: String,
    kind: String,
    vector: Option<u32>,
    ec: Option<u32>,
    pc: u64,
    sp: u64,
    fault: Fault,
    registers: BTreeMap<String, String>,
    mapping: Mapping,
}

fn fail(msg: impl Into<String>) -> BerryError {
    BerryError::protocol(format!("crash-receipt: {}", msg.into()))
}

fn canonical_arch(s: &str) -> Option<String> {
    match s.trim().to_ascii_lowercase().as_str() {
        "x86_64" | "x86-64" | "amd64" | "x86" => Some("x86_64".into()),
        "aarch64" | "arm64" => Some("aarch64".into()),
        _ => None,
    }
}

fn parse_hex(s: &str, what: &str) -> Result<u64> {
    let d = s
        .strip_prefix("0x")
        .or_else(|| s.strip_prefix("0X"))
        .ok_or_else(|| fail(format!("{what} 必须是 0x 十六进制")))?;
    if d.is_empty() || d.len() > 16 || !d.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(fail(format!("{what} 十六进制非法")));
    }
    u64::from_str_radix(d, 16).map_err(|_| fail(format!("{what} 超出 u64")))
}

fn hex(v: u64) -> String {
    format!("0x{v:016x}")
}

fn sha256(data: &[u8]) -> String {
    // Keep the host tool on the repository's existing self-contained SHA-256
    // implementation instead of adding another dependency.
    mkapp::cpio::sha256_hex(data)
}

fn valid_digest(s: &str) -> bool {
    s.len() == SHA256_HEX_LEN && s.bytes().all(|b| b.is_ascii_hexdigit()) && s == s.to_ascii_lowercase()
}

fn mapping_digest(mapping: &Mapping) -> String {
    let value = serde_json::json!({
        "status": mapping.status,
        "source": mapping.source,
        "complete": mapping.complete,
        "ttbr0": mapping.ttbr0,
        "asid": mapping.asid,
        "task_ttbr0": mapping.task_ttbr0,
        "task_asid": mapping.task_asid,
        "walks": mapping.walks,
    });
    sha256(serde_json::to_string(&value).expect("mapping JSON is infallible").as_bytes())
}

fn empty_mapping() -> Mapping {
    let mut m = Mapping {
        status: "NOT_COLLECTED".into(),
        source: "none".into(),
        complete: false,
        ttbr0: None,
        asid: None,
        task_ttbr0: None,
        task_asid: None,
        walks: Vec::new(),
        digest: String::new(),
    };
    m.digest = mapping_digest(&m);
    m
}

fn mapping_from_exn(
    ttbr0: Option<String>,
    asid: Option<String>,
    task_ttbr0: Option<String>,
    task_asid: Option<String>,
    walks: Vec<MappingWalk>,
) -> Mapping {
    let mut m = Mapping {
        status: "COLLECTED".into(),
        source: "aarch64-exnsite".into(),
        complete: false,
        ttbr0,
        asid,
        task_ttbr0,
        task_asid,
        walks,
        digest: String::new(),
    };
    m.digest = mapping_digest(&m);
    m
}

fn parse_meta_line(line: &str, meta: &mut Meta) -> Result<bool> {
    let Some((key, val)) = line.split_once('=') else {
        return Ok(false);
    };
    let val = val.trim();
    match key.trim() {
        "arch" => {
            let arch = canonical_arch(val).ok_or_else(|| fail("arch 值未知"))?;
            if let Some(old) = &meta.arch {
                if old != &arch {
                    return Err(fail("arch 重复且不一致"));
                }
            }
            meta.arch = Some(arch);
            Ok(true)
        }
        "boot_id" => {
            if val.is_empty() || val.len() > 128 || val.bytes().any(|b| b.is_ascii_whitespace()) {
                return Err(fail("boot_id 缺失或含空白"));
            }
            if let Some(old) = &meta.boot_id {
                if old != val {
                    return Err(fail("boot_id 重复且不一致"));
                }
            }
            meta.boot_id = Some(val.into());
            Ok(true)
        }
        "commit" => {
            if val.is_empty() || val.len() > 128 || val.bytes().any(|b| b.is_ascii_whitespace()) {
                return Err(fail("commit 缺失或含空白"));
            }
            if let Some(old) = &meta.commit {
                if old != val {
                    return Err(fail("commit 重复且不一致"));
                }
            }
            meta.commit = Some(val.into());
            Ok(true)
        }
        "task" => {
            if val.is_empty() || val.len() > 128 || val.bytes().any(|b| b.is_ascii_whitespace()) {
                return Err(fail("task 缺失或含空白"));
            }
            if let Some(old) = &meta.task {
                if old != val {
                    return Err(fail("task 重复且不一致"));
                }
            }
            meta.task = Some(val.into());
            Ok(true)
        }
        _ => Ok(false),
    }
}

fn value_token<'a>(tokens: &'a [&'a str], key: &str) -> Option<&'a str> {
    tokens.iter().find_map(|t| t.strip_prefix(key))
}

fn parse_kv_hex(tokens: &[&str], key: &str, what: &str) -> Result<u64> {
    let raw = value_token(tokens, key).ok_or_else(|| fail(format!("缺少 {what}")))?;
    parse_hex(raw, what)
}

fn known_aarch_ec(ec: u32) -> bool {
    AARCH_ECS.contains(&ec) || DEBUG_ECS.contains(&ec)
}

fn debug_ec(ec: u32) -> bool {
    DEBUG_ECS.contains(&ec)
}

fn aarch_name(ec: u32) -> &'static str {
    match ec {
        0x00 => "Unknown",
        0x07 => "FP/SIMD-trap",
        0x0d => "FP/trap",
        0x15 => "SVC",
        0x20 => "I-abort(lower)",
        0x21 => "I-abort(current)",
        0x22 => "PC-align",
        0x24 => "D-abort(lower)",
        0x25 => "D-abort(current)",
        0x26 => "SP-align",
        0x2f => "SError",
        0x3c => "BRK",
        _ => "other",
    }
}

fn parse_x86(_raw: &[u8], lines: &[String], meta: &Meta) -> Result<ParsedEvent> {
    let mut header: Option<(u32, String, BTreeMap<String, u64>)> = None;
    let mut regs = BTreeMap::new();
    let mut saw_event = false;
    for line in lines {
        let t = line.trim();
        if t.is_empty() || parse_meta_line(t, &mut Meta::default())? {
            continue;
        }
        if t.starts_with("EXC dump ") {
            if header.is_some() {
                return Err(fail("x86 输入含重复 EXC dump"));
            }
            saw_event = true;
            let toks: Vec<_> = t.split_whitespace().collect();
            let vec_s = value_token(&toks, "vec=").ok_or_else(|| fail("x86 缺 vec"))?;
            let vec = vec_s.parse::<u32>().map_err(|_| fail("x86 vec 非十进制"))?;
            let name = toks.get(3).ok_or_else(|| fail("x86 缺异常名"))?.to_string();
            if vec >= 32 {
                return Err(fail("x86 vec 越界"));
            }
            let names = [
                "#DE", "#DB", "NMI", "#BP", "#OF", "#BR", "#UD", "#NM", "#DF", "#CO", "#TS",
                "#NP", "#SS", "#GP", "#PF", "rsvd", "#MF", "#AC", "#MC", "#XM", "#VE", "#CP",
                "rsvd", "rsvd", "rsvd", "rsvd", "rsvd", "rsvd", "#HV", "#VC", "#SX", "rsvd",
            ];
            if name != names[vec as usize] {
                return Err(fail("x86 vec/name 字段不一致"));
            }
            let mut values = BTreeMap::new();
            for key in ["err=", "rip=", "cs=", "rfl=", "cr2=", "rsp=", "ss="] {
                if let Some(v) = value_token(&toks, key) {
                    values.insert(key.trim_end_matches('=').into(), parse_hex(v, key)?);
                }
            }
            for required in ["err", "rip", "cs", "rfl"] {
                if !values.contains_key(required) {
                    return Err(fail(format!("x86 缺 {required}")));
                }
            }
            if vec == 14 && !values.contains_key("cr2") {
                return Err(fail("x86 #PF 缺 cr2"));
            }
            header = Some((vec, name, values));
            continue;
        }
        let mut toks = t.split_whitespace();
        let Some(first) = toks.next() else { continue };
        let Some((key, rawval)) = first.split_once('=') else {
            return Err(fail("x86 含无法识别的尾随文本"));
        };
        if !matches!(key, "rax" | "rcx" | "rdx" | "rbx" | "rbp" | "rsi" | "rdi" | "r8" | "r9" | "r10" | "r11" | "r12" | "r13" | "r14" | "r15") {
            return Err(fail(format!("x86 未知字段 {key}")));
        }
        if regs.insert(key.into(), hex(parse_hex(rawval, key)?)).is_some() {
            return Err(fail(format!("x86 重复寄存器 {key}")));
        }
        if toks.next().is_some() {
            return Err(fail("x86 寄存器行含尾随字段"));
        }
    }
    let (vector, _name, values) = header.ok_or_else(|| fail("x86 缺 EXC dump"))?;
    if !saw_event || regs.len() != 15 {
        return Err(fail("x86 寄存器全集缺失"));
    }
    let sp = *values.get("rsp").ok_or_else(|| fail("x86 缺 rsp（sp）"))?;
    for (k, v) in &values {
        if k == "err" || k == "rip" {
            if k == "err" {
                regs.insert(k.clone(), hex(*v));
            }
        } else {
            regs.insert(k.clone(), hex(*v));
        }
    }
    let pc = values.get("rip").copied().ok_or_else(|| fail("x86 缺 rip"))?;
    let cr2 = values.get("cr2").copied().map(hex);
    Ok(ParsedEvent {
        arch: "x86_64".into(),
        boot_id: meta.boot_id.clone().ok_or_else(|| fail("x86 缺 boot_id"))?,
        task: meta.task.clone().ok_or_else(|| fail("x86 缺 task"))?,
        kind: "crash".into(),
        vector: Some(vector),
        ec: None,
        pc,
        sp,
        fault: Fault { esr: None, cr2: cr2.clone(), far: None },
        registers: regs,
        mapping: empty_mapping(),
    })
}

fn parse_walk(t: &str) -> Result<MappingWalk> {
    let mut toks = t.trim_start_matches('[').trim_end_matches(']').split_whitespace();
    if toks.next() != Some("walk") {
        return Err(fail("exnsite walk 行头错误"));
    }
    let tag = toks.next().ok_or_else(|| fail("walk 缺 tag"))?.to_string();
    let mut out = MappingWalk {
        tag,
        va: None,
        e1: None,
        e2: None,
        leaf: None,
        pa: None,
        mem: Vec::new(),
        va_words: Vec::new(),
    };
    for tok in toks {
        let Some((key, val)) = tok.split_once('=') else {
            continue;
        };
        match key {
            "va" => {
                if val.contains(',') {
                    for w in val.trim_end_matches(',').split(',') {
                        if !w.is_empty() {
                            out.va_words.push(hex(parse_hex(w, "walk va")?));
                        }
                    }
                } else if val != "skipped" && val != "fault" {
                    out.va = Some(hex(parse_hex(val, "walk va")?));
                }
            }
            "e1" | "e2" | "leaf" | "pa" => {
                if val != "oob" && val != "invalid" && val != "skipped" {
                    let h = Some(hex(parse_hex(val, key)?));
                    match key {
                        "e1" => out.e1 = h,
                        "e2" => out.e2 = h,
                        "leaf" => out.leaf = h,
                        "pa" => out.pa = h,
                        _ => unreachable!(),
                    }
                }
            }
            "mem" => {
                if val != "skipped" {
                    for w in val.trim_end_matches(',').split(',') {
                        if !w.is_empty() {
                            out.mem.push(hex(parse_hex(w, "walk mem")?));
                        }
                    }
                }
            }
            "va_words" => {
                for w in val.trim_end_matches(',').split(',') {
                    if !w.is_empty() {
                        out.va_words.push(hex(parse_hex(w, "walk va")?));
                    }
                }
            }
            // The UART calls the virtual-memory sample simply `va=`.  A second
            // sample in a hand-authored fixture may use `va_words=`; both are
            // accepted, while unknown fields remain harmless diagnostics.
            _ => {}
        }
    }
    Ok(out)
}

fn parse_aarch(raw_lines: &[String], meta: &Meta) -> Result<ParsedEvent> {
    let mut ec = None;
    let mut iss = None;
    let mut pc = None;
    let mut far = None;
    let mut sp = None;
    let mut spsr = None;
    let mut regs = BTreeMap::new();
    let mut walks = Vec::new();
    let mut exn: Option<(String, String, String, String)> = None;
    let mut saw_header = false;
    let mut saw_event = false;
    for line in raw_lines {
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        if parse_meta_line(t, &mut Meta::default())? {
            continue;
        }
        if t.starts_with("=== EXCEPTION:") {
            if saw_header {
                return Err(fail("aarch64 输入含重复 EXCEPTION"));
            }
            saw_header = true;
            saw_event = true;
            continue;
        }
        if t.starts_with("EC=") {
            let toks: Vec<_> = t.split_whitespace().collect();
            let e = parse_hex(value_token(&toks, "EC=").ok_or_else(|| fail("aarch64 缺 EC"))?, "EC")?;
            if e > 0x3f || !known_aarch_ec(e as u32) {
                return Err(fail(format!("未知 EC 0x{e:x}")));
            }
            let name = toks
                .iter()
                .find_map(|s| s.strip_prefix('(').and_then(|v| v.strip_suffix(')')))
                .unwrap_or("other");
            if !debug_ec(e as u32) && name != aarch_name(e as u32) {
                return Err(fail("EC 名称与值不一致"));
            }
            ec = Some(e as u32);
            if let Some(v) = value_token(&toks, "ISS=") {
                iss = Some(parse_hex(v, "ISS")?);
            }
            continue;
        }
        if t.starts_with("PC") {
            // `put_kv(b"  PC  =0x", ...)` intentionally leaves two spaces
            // before `=` in UART text; normalize only this presentation quirk.
            let normalized = t.replace("  =", "=").replace(" =", "=");
            let toks: Vec<_> = normalized.split_whitespace().collect();
            pc = Some(parse_kv_hex(&toks, "PC=", "PC")?);
            far = Some(parse_kv_hex(&toks, "FAR=", "FAR")?);
            sp = Some(parse_kv_hex(&toks, "SP=", "SP")?);
            spsr = Some(parse_kv_hex(&toks, "SPSR=", "SPSR")?);
            continue;
        }
        if t.starts_with('x') {
            let (key, val) = t.split_once('=').ok_or_else(|| fail("aarch64 寄存器行坏"))?;
            let idx = key[1..].parse::<u8>().map_err(|_| fail("aarch64 寄存器编号坏"))?;
            if idx > 30 {
                return Err(fail("aarch64 寄存器编号越界"));
            }
            let name = format!("x{idx}");
            if regs.insert(name.clone(), hex(parse_hex(val, &name)?)).is_some() {
                return Err(fail(format!("重复寄存器 {name}")));
            }
            continue;
        }
        if t.starts_with("[exn site '") {
            let inner = t.trim_start_matches("[exn site '");
            let Some((task, rest)) = inner.split_once("' ") else {
                return Err(fail("exnsite 任务名坏"));
            };
            let toks: Vec<_> = rest.trim_end_matches(']').split_whitespace().collect();
            let tt = parse_hex(value_token(&toks, "tt=").ok_or_else(|| fail("exnsite 缺 tt"))?, "tt")?;
            let asid = parse_hex(value_token(&toks, "asid=").ok_or_else(|| fail("exnsite 缺 asid"))?, "asid")?;
            let task_tt = parse_hex(value_token(&toks, "task_tt=").ok_or_else(|| fail("exnsite 缺 task_tt"))?, "task_tt")?;
            let task_asid = parse_hex(value_token(&toks, "task_asid=").ok_or_else(|| fail("exnsite 缺 task_asid"))?, "task_asid")?;
            exn = Some((task.into(), hex(tt), hex(asid), format!("{}|{}", hex(task_tt), hex(task_asid))));
            continue;
        }
        if t.starts_with("[walk ") {
            walks.push(parse_walk(t)?);
            continue;
        }
        if t.starts_with("-> ") || t.starts_with("fatal") {
            continue;
        }
        return Err(fail("aarch64 含无法识别的尾随文本"));
    }
    if !saw_event || !saw_header {
        return Err(fail("aarch64 缺 EXCEPTION 头"));
    }
    let ec = ec.ok_or_else(|| fail("aarch64 缺 EC"))?;
    let iss = iss.ok_or_else(|| fail("aarch64 缺 ISS"))?;
    let pc = pc.ok_or_else(|| fail("aarch64 缺 PC"))?;
    let far = far.ok_or_else(|| fail("aarch64 缺 FAR"))?;
    let sp = sp.ok_or_else(|| fail("aarch64 缺 SP"))?;
    let spsr = spsr.ok_or_else(|| fail("aarch64 缺 SPSR"))?;
    if regs.len() != 31 {
        return Err(fail("aarch64 寄存器全集缺失"));
    }
    let esr = (u64::from(ec) << 26) | (iss & 0x03ff_ffff);
    let (task_from_exn, tt, asid, task_pair) = exn.map(|(task, tt, asid, pair)| {
        let mut it = pair.split('|');
        (Some(task), Some(tt), Some(asid), Some((it.next().unwrap().to_string(), it.next().unwrap().to_string())))
    }).unwrap_or((None, None, None, None));
    let task = meta.task.clone().or(task_from_exn).ok_or_else(|| fail("aarch64 缺 task"))?;
    let (task_ttbr0, task_asid) = task_pair.map(|(a, b)| (Some(a), Some(b))).unwrap_or((None, None));
    let mapping = if tt.is_some() || !walks.is_empty() {
        mapping_from_exn(tt, asid, task_ttbr0, task_asid, walks)
    } else {
        empty_mapping()
    };
    regs.insert("spsr".into(), hex(spsr));
    let kind = if debug_ec(ec) { "debug-stop" } else { "crash" };
    Ok(ParsedEvent {
        arch: "aarch64".into(),
        boot_id: meta.boot_id.clone().ok_or_else(|| fail("aarch64 缺 boot_id"))?,
        task,
        kind: kind.into(),
        vector: None,
        ec: Some(ec),
        pc,
        sp,
        fault: Fault { esr: Some(hex(esr)), cr2: None, far: Some(hex(far)) },
        registers: regs,
        mapping,
    })
}

fn parse_dstp(raw: &[u8], meta: &Meta) -> Result<ParsedEvent> {
    let rec = berry_cbox::DebugStopMirror::decode(raw).ok_or_else(|| fail("DSTP 必须恰为 104B"))?;
    let ec = ((rec.esr >> 26) & 0x3f) as u32;
    if !known_aarch_ec(ec) {
        return Err(fail(format!("DSTP 未知 EC 0x{ec:x}")));
    }
    let mut regs = BTreeMap::new();
    for (i, value) in rec.x.iter().enumerate() {
        regs.insert(format!("x{i}"), hex(*value));
    }
    Ok(ParsedEvent {
        arch: "aarch64".into(),
        boot_id: meta.boot_id.clone().ok_or_else(|| fail("DSTP 缺 boot_id"))?,
        task: meta.task.clone().unwrap_or_else(|| "debug-stop".into()),
        kind: "debug-stop".into(),
        vector: None,
        ec: Some(ec),
        pc: rec.pc,
        sp: rec.sp,
        fault: Fault { esr: Some(hex(rec.esr)), cr2: None, far: Some(hex(rec.far)) },
        registers: regs,
        mapping: empty_mapping(),
    })
}

fn parse_cbox(raw_lines: &[String], meta: &Meta) -> Result<Vec<ParsedEvent>> {
    let mut out = Vec::new();
    let mut seen = BTreeMap::<(u32, u32), ()>::new();
    for line in raw_lines {
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        if t.starts_with("arch=") || t.starts_with("boot_id=") || t.starts_with("commit=") || t.starts_with("task=") {
            continue;
        }
        let (boot, rec) = berry_cbox::line_parse(t.as_bytes()).ok_or_else(|| fail("CBOX.LOG 坏行或尾随垃圾"))?;
        if seen.insert((boot, rec.seq), ()).is_some() {
            return Err(fail("CBOX.LOG 重复 (boot,seq) 记录"));
        }
        let ec = ((rec.esr >> 26) & 0x3f) as u32;
        if !known_aarch_ec(ec) {
            return Err(fail(format!("CBOX.LOG 未知 EC 0x{ec:x}")));
        }
        let end = rec.name.iter().position(|b| *b == 0).unwrap_or(rec.name.len());
        let task = String::from_utf8_lossy(&rec.name[..end]).into_owned();
        if task.is_empty() {
            return Err(fail("CBOX.LOG 缺 task"));
        }
        let mut regs = BTreeMap::new();
        regs.insert("x19".into(), hex(rec.x19));
        regs.insert("x20".into(), hex(rec.x20));
        regs.insert("x21".into(), hex(rec.x21));
        out.push(ParsedEvent {
            arch: meta.arch.clone().unwrap_or_else(|| "aarch64".into()),
            boot_id: meta.boot_id.clone().unwrap_or_else(|| boot.to_string()),
            task,
            kind: "cbox".into(),
            vector: None,
            ec: Some(ec),
            pc: rec.pc,
            sp: rec.sp,
            fault: Fault { esr: Some(hex(rec.esr)), cr2: None, far: Some(hex(rec.far)) },
            registers: regs,
            mapping: empty_mapping(),
        });
    }
    if out.is_empty() {
        return Err(fail("CBOX.LOG 无记录"));
    }
    Ok(out)
}

fn line_vec(raw: &[u8]) -> Result<Vec<String>> {
    let text = std::str::from_utf8(raw).map_err(|_| fail("文本输入不是 UTF-8"))?;
    Ok(text
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line).to_string())
        .collect())
}

fn collect_meta(lines: &[String], args: &Meta) -> Result<Meta> {
    let mut meta = args.clone();
    for line in lines {
        let t = line.trim();
        if !t.is_empty() {
            let _ = parse_meta_line(t, &mut meta)?;
        }
    }
    Ok(meta)
}

fn resolve_symbols(task: &str, pc: u64, dir: Option<&Path>) -> Symbols {
    let Some(dir) = dir else {
        return Symbols { status: "NOT_PROVEN".into(), source: None, name: None, offset: None };
    };
    let mut candidates = Vec::<PathBuf>::new();
    if dir.is_file() {
        candidates.push(dir.to_path_buf());
    } else if dir.is_dir() {
        for rel in [
            task,
            "berry-kernel",
            "kernel",
            "target/debug/berry-kernel",
            "cargo-target/aarch64-unknown-none/debug/berry-kernel",
            "cargo-target/x86_64-unknown-none/debug/berry-kernel",
        ] {
            candidates.push(dir.join(rel));
        }
        if let Ok(rd) = fs::read_dir(dir) {
            let mut extra: Vec<_> = rd.filter_map(|e| e.ok().map(|x| x.path())).filter(|p| p.is_file()).collect();
            extra.sort();
            candidates.extend(extra);
        }
    }
    for path in candidates {
        let Ok(bytes) = fs::read(&path) else { continue };
        let Ok(syms) = symbolize::load_symbols(&bytes) else { continue };
        let Some((sym, off)) = symbolize::nearest(&syms, pc) else { continue };
        return Symbols {
            status: "resolved".into(),
            source: Some(path.display().to_string()),
            name: Some(sym.name.clone()),
            offset: Some(format!("0x{off:x}")),
        };
    }
    Symbols { status: "NOT_PROVEN".into(), source: None, name: None, offset: None }
}

fn parsed_to_receipt(event: ParsedEvent, raw_digest: &str, commit: &str, symbols: Symbols) -> Receipt {
    Receipt {
        schema: SCHEMA.into(),
        arch: event.arch,
        boot_id: event.boot_id,
        commit: commit.into(),
        task: event.task,
        kind: event.kind,
        vector: event.vector,
        ec: event.ec,
        pc: hex(event.pc),
        sp: hex(event.sp),
        fault: event.fault,
        registers: event.registers,
        raw_sha256: raw_digest.into(),
        status: event.mapping.status.clone(),
        mapping: event.mapping,
        symbols,
    }
}

fn validate_receipt(r: &Receipt, expected_arch: Option<&str>, expected_commit: Option<&str>, raw: Option<&[u8]>) -> Result<()> {
    if r.schema != SCHEMA {
        return Err(fail("schema 不匹配"));
    }
    let arch = canonical_arch(&r.arch).ok_or_else(|| fail("receipt arch 未知"))?;
    if let Some(want) = expected_arch {
        let want = canonical_arch(want).ok_or_else(|| fail("期望 arch 未知"))?;
        if arch != want {
            return Err(fail("arch 不匹配"));
        }
    }
    if r.boot_id.trim().is_empty() || r.commit.trim().is_empty() || r.task.trim().is_empty() {
        return Err(fail("receipt 缺 boot_id/commit/task"));
    }
    if let Some(want) = expected_commit {
        if r.commit != want {
            return Err(fail("commit 不匹配"));
        }
    }
    if !valid_digest(&r.raw_sha256) {
        return Err(fail("raw_sha256 非规范 64 位小写十六进制"));
    }
    if let Some(raw) = raw {
        if sha256(raw) != r.raw_sha256 {
            return Err(fail("raw_sha256 对不上输入"));
        }
    }
    if !matches!(r.kind.as_str(), "crash" | "cbox" | "debug-stop") {
        return Err(fail("kind 未知"));
    }
    if !matches!(r.status.as_str(), "NOT_COLLECTED" | "COLLECTED") || r.status != r.mapping.status {
        return Err(fail("status 与 mapping.status 不一致"));
    }
    if r.mapping.complete {
        return Err(fail("mapping 不得声称 complete"));
    }
    if !valid_digest(&r.mapping.digest) || mapping_digest(&r.mapping) != r.mapping.digest {
        return Err(fail("mapping digest 不匹配"));
    }
    if r.mapping.status == "COLLECTED" {
        for walk in &r.mapping.walks {
            if walk.tag == "pc" {
                if let Some(va) = &walk.va {
                    if va != &r.pc {
                        return Err(fail("mapping pc 与 receipt pc 不一致"));
                    }
                }
            }
            if walk.tag == "far" {
                if let (Some(va), Some(far)) = (&walk.va, &r.fault.far) {
                    if va != far {
                        return Err(fail("mapping far 与 receipt far 不一致"));
                    }
                }
            }
        }
    }
    if !matches!(r.symbols.status.as_str(), "NOT_PROVEN" | "resolved") {
        return Err(fail("symbols.status 未知"));
    }
    if r.symbols.status == "resolved"
        && (r.symbols.source.is_none() || r.symbols.name.is_none() || r.symbols.offset.is_none())
    {
        return Err(fail("resolved symbols 缺字段"));
    }
    let _ = parse_hex(&r.pc, "pc")?;
    let _ = parse_hex(&r.sp, "sp")?;
    if let Some(ec) = r.ec {
        if arch != "aarch64" || !known_aarch_ec(ec) {
            return Err(fail("ec 与 arch/词表不符"));
        }
        if r.fault.esr.is_none() || r.fault.far.is_none() {
            return Err(fail("aarch64 fault 缺 esr/far"));
        }
        let esr = parse_hex(r.fault.esr.as_deref().unwrap(), "esr")?;
        if ((esr >> 26) & 0x3f) as u32 != ec {
            return Err(fail("ec/esr 字段不一致"));
        }
    } else if arch != "x86_64" {
        return Err(fail("非 x86 receipt 缺 ec"));
    }
    if arch == "x86_64" && r.vector.is_none() {
        return Err(fail("x86 receipt 缺 vector"));
    }
    if r.kind == "debug-stop" && r.kind == "crash" {
        return Err(fail("debug-stop 不得当 crash"));
    }
    let required: Vec<String> = match (arch.as_str(), r.kind.as_str()) {
        ("x86_64", _) => ["rax", "rcx", "rdx", "rbx", "rbp", "rsi", "rdi", "r8", "r9", "r10", "r11", "r12", "r13", "r14", "r15", "cs", "rfl", "err"]
            .into_iter().map(str::to_string).collect(),
        ("aarch64", "cbox") => ["x19", "x20", "x21"].into_iter().map(str::to_string).collect(),
        ("aarch64", "debug-stop") => (0..8).map(|i| format!("x{i}")).collect(),
        _ => (0..31).map(|i| format!("x{i}")).chain(std::iter::once("spsr".into())).collect(),
    };
    for key in required {
        let value = r.registers.get(&key).ok_or_else(|| fail(format!("registers 缺 {key}")))?;
        let _ = parse_hex(value, &format!("registers.{key}"))?;
    }
    Ok(())
}

/// Parse raw UART/CBOX/DSTP bytes into complete receipts.  No stdout is touched
/// by this function; callers can validate all events before emitting JSONL.
pub fn parse_raw(raw: &[u8], mut meta: Meta, arch: Option<&str>, commit: Option<&str>, elf_dir: Option<&Path>) -> Result<Vec<Receipt>> {
    if raw.starts_with(b"DSTP") {
        if let Some(a) = arch {
            let want = canonical_arch(a).ok_or_else(|| fail("期望 arch 未知"))?;
            if want != "aarch64" { return Err(fail("DSTP arch 错误")); }
            meta.arch = Some(want);
        }
        let event = parse_dstp(raw, &meta)?;
        let c = commit.or(meta.commit.as_deref()).ok_or_else(|| fail("DSTP 缺 commit"))?;
        let digest = sha256(raw);
        let symbols = resolve_symbols(&event.task, event.pc, elf_dir);
        let r = parsed_to_receipt(event, &digest, c, symbols);
        validate_receipt(&r, arch, Some(c), Some(raw))?;
        return Ok(vec![r]);
    }
    let lines = line_vec(raw)?;
    meta = collect_meta(&lines, &meta)?;
    if let Some(a) = arch {
        let want = canonical_arch(a).ok_or_else(|| fail("期望 arch 未知"))?;
        if let Some(got) = &meta.arch {
            if got != &want { return Err(fail("arch 不匹配")); }
        }
        meta.arch = Some(want);
    }
    let first = lines.iter().map(|s| s.trim()).find(|s| !s.is_empty() && !s.contains('='));
    let is_cbox = lines.iter().any(|s| s.trim().starts_with("CBOX v1 "));
    let event = if is_cbox {
        // Keep the existing crash-log parser as the CBOX line-format authority;
        // this adapter only adds the per-record receipt envelope.
        let ledger = lines
            .iter()
            .filter(|s| s.trim().starts_with("CBOX v1 "))
            .map(|s| format!("{}\n", s.trim()))
            .collect::<String>();
        let (_, rejected) = crate::crashlog::parse_ledger(ledger.as_bytes());
        if rejected != 0 {
            return Err(fail("CBOX.LOG 坏行或尾随垃圾"));
        }
        parse_cbox(&lines, &meta)?
    } else if lines.iter().any(|s| s.trim().starts_with("EXC dump ")) {
        vec![parse_x86(raw, &lines, &meta)?]
    } else if lines.iter().any(|s| s.trim().starts_with("=== EXCEPTION:")) {
        vec![parse_aarch(&lines, &meta)?]
    } else {
        return Err(fail(format!("无法识别原始格式{}", first.map(|x| format!("（首行 {x:?}）")).unwrap_or_default())));
    };
    let c = commit.or(meta.commit.as_deref()).ok_or_else(|| fail("缺 commit"))?;
    let digest = sha256(raw);
    let mut out = Vec::with_capacity(event.len());
    for e in event {
        if let Some(got) = &meta.arch {
            if got != &e.arch { return Err(fail("arch 与输入事件不一致")); }
        }
        let symbols = resolve_symbols(&e.task, e.pc, elf_dir);
        let r = parsed_to_receipt(e, &digest, c, symbols);
        validate_receipt(&r, arch, Some(c), Some(raw))?;
        out.push(r);
    }
    Ok(out)
}

fn parse_receipt_lines(buf: &[u8]) -> Result<Vec<Receipt>> {
    let text = std::str::from_utf8(buf).map_err(|_| fail("receipt 不是 UTF-8"))?;
    let mut out = Vec::new();
    let mut seen = BTreeMap::<String, ()>::new();
    for (idx, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            return Err(fail(format!("receipt 第 {} 行为空", idx + 1)));
        }
        let value: serde_json::Value = serde_json::from_str(line).map_err(|_| fail(format!("receipt 第 {} 行不是 JSON", idx + 1)))?;
        if !value.is_object() {
            return Err(fail(format!("receipt 第 {} 行不是对象", idx + 1)));
        }
        let r: Receipt = serde_json::from_value(value)?;
        let key = format!("{}:{}:{}:{}", r.boot_id, r.task, r.pc, r.raw_sha256);
        if seen.insert(key, ()).is_some() {
            return Err(fail("receipt 重复事件"));
        }
        out.push(r);
    }
    if out.is_empty() {
        return Err(fail("receipt 为空"));
    }
    Ok(out)
}

/// CLI entry point.  `--verify` accepts either a JSONL receipt (`--raw` may be
/// supplied to bind its digest to the source bytes) or a raw source and performs
/// the same all-or-nothing parse/validation path before printing.
pub fn command(
    input: Option<&Path>,
    receipt_positional: Option<&Path>,
    raw_path: Option<&Path>,
    verify: bool,
    arch: Option<&str>,
    boot_id: Option<&str>,
    task: Option<&str>,
    commit: Option<&str>,
    elf_dir: Option<&Path>,
    json: bool,
) -> Result<()> {
    let source = input.or(receipt_positional);
    let data = if let Some(path) = source {
        fs::read(path).map_err(|e| fail(format!("读 {}: {e}", path.display())))?
    } else {
        let mut buf = Vec::new();
        std::io::stdin().read_to_end(&mut buf).map_err(|e| fail(format!("读 stdin: {e}")))?;
        buf
    };
    let mut meta = Meta::default();
    meta.arch = arch.and_then(canonical_arch);
    meta.boot_id = boot_id.map(str::to_string);
    meta.task = task.map(str::to_string);
    meta.commit = commit.map(str::to_string);
    let receipts = if verify && data.iter().copied().find(|b| !b.is_ascii_whitespace()) == Some(b'{') {
        let raw = if let Some(p) = raw_path {
            Some(fs::read(p).map_err(|e| fail(format!("读 raw {}: {e}", p.display())))?)
        } else {
            None
        };
        let rs = parse_receipt_lines(&data)?;
        for r in &rs {
            validate_receipt(r, arch, commit, raw.as_deref())?;
            if r.symbols.status == "resolved" {
                let Some(dir) = elf_dir else {
                    return Err(fail("resolved symbols 必须显式 --elf-dir"));
                };
                let Some(src) = &r.symbols.source else {
                    return Err(fail("resolved symbols 缺 source"));
                };
                let path = Path::new(src);
                if !path.is_file() || !path.starts_with(dir) {
                    return Err(fail("resolved symbols source 不在 --elf-dir"));
                }
            }
        }
        rs
    } else {
        let raw_for_verify = if let Some(p) = raw_path {
            fs::read(p).map_err(|e| fail(format!("读 raw {}: {e}", p.display())))?
        } else {
            data.clone()
        };
        let rs = parse_raw(&data, meta, arch, commit, elf_dir)?;
        if verify {
            for r in &rs {
                validate_receipt(r, arch, commit, Some(&raw_for_verify))?;
            }
        }
        rs
    };
    if json {
        for r in receipts {
            println!("{}", serde_json::to_string(&r)?);
        }
    } else {
        for r in receipts {
            println!("{} arch={} kind={} task={} status={}", r.schema, r.arch, r.kind, r.task, r.status);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const COMMIT: &str = "0123456789abcdef0123456789abcdef01234567";

    #[test]
    fn mapping_digest_is_stable_and_not_complete() {
        let m = empty_mapping();
        assert_eq!(m.status, "NOT_COLLECTED");
        assert!(!m.complete);
        assert_eq!(m.digest, mapping_digest(&m));
    }

    #[test]
    fn rejects_unknown_aarch_ec_without_partial_receipt() {
        let raw = format!(
            "arch=aarch64\nboot_id=b\ncommit={COMMIT}\ntask=t\n=== EXCEPTION: sync ===\n  EC=0x2a (other) ISS=0x0\n"
        );
        assert!(parse_raw(raw.as_bytes(), Meta::default(), None, None, None).is_err());
    }

    #[test]
    fn cbox_is_many_events_not_one_aggregate() {
        let line = b"CBOX v1 seq=1 kind=el0 task=user pc=0x0000000000001000 far=0x0000000000002000 esr=0x0000000090000000 lr=0x0000000000001000 sp=0x0000000000003000 x19=0x1 x20=0x2 x21=0x3 vct=1 boot=7\n";
        let rs = parse_raw(line, Meta { commit: Some(COMMIT.into()), ..Meta::default() }, Some("aarch64"), None, None).unwrap();
        assert_eq!(rs.len(), 1);
        assert_eq!(rs[0].kind, "cbox");
        assert_eq!(rs[0].mapping.status, "NOT_COLLECTED");
    }
}
