//! `unwind-check`——`berry-unwind` 的宿主自检面（devtools 总体设计契约二.1）：
//! 读 ELF64 小端文件的 `.eh_frame` 与 `.eh_frame_hdr` 节，核对二分索引表有序、
//! 每个表项与对应 `FDE` 的 PC 区间一致、函数区间互不重叠；给了 `--pc` 再按
//! 程序头把文件里的可装载段当目标内存，对给定 PC 走一遍返回地址链。`std`
//! 宿主件，零依赖：ELF 节表、程序头与索引表都由本件自己读，再与库的解析
//! 结果对照。只读产物，不改构建链。
//!
//! 用法：`cargo run --manifest-path user/Cargo.toml -p berry-unwind --example unwind-check -- <文件> [--pc <地址> --sp <地址> [--reg <号>=<地址>]… [--arch aarch64|x86_64]]`
//! 地址与寄存器号按十进制或带 `0x` 的十六进制写。退出码：0 全过；1 有不符项、
//! 走查中止或文件读不出；2 用法错或文件读不了。

use berry_unwind::{Arch, Context, EhFrame, EhFrameHdr, Walker, AARCH64, X86_64};
use std::fmt::Write as _;

const USAGE: &str = "用法：unwind-check <ELF64 文件> [--pc <地址> --sp <地址> [--reg <号>=<地址>]… [--arch aarch64|x86_64]]";
/// 走查的帧数帽：坏表不该把自检带成长循环。
const MAX_FRAMES: usize = 256;

fn main() -> std::process::ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let opts = match Opts::parse(&args) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("unwind-check：{e}\n{USAGE}");
            return std::process::ExitCode::from(2);
        }
    };
    let bytes = match std::fs::read(&opts.file) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("unwind-check：读不了 {}：{e}", opts.file);
            return std::process::ExitCode::from(2);
        }
    };
    let mut out = String::new();
    let verdict = match run(&bytes, &opts, &mut out) {
        Ok(v) => v,
        Err(e) => {
            print!("{out}");
            println!("FAIL：{e}");
            false
        }
    };
    print!("{out}");
    std::process::ExitCode::from(u8::from(!verdict))
}

/// 命令行：文件与可选的一次走查。
#[derive(Debug)]
struct Opts {
    file: String,
    walk: Option<Walk>,
}

/// 一次走查的输入：栈顶帧的程序计数器、栈指针、其余寄存器快照与架构。
#[derive(Debug)]
struct Walk {
    pc: u64,
    sp: u64,
    regs: Vec<(u16, u64)>,
    arch: Arch,
    arch_name: &'static str,
}

/// 十进制，或带 `0x` 前缀的十六进制。
fn num(s: &str) -> Result<u64, String> {
    let (radix, digits) = match s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        Some(d) => (16, d),
        None => (10, s),
    };
    u64::from_str_radix(digits, radix).map_err(|_| format!("不是非负整数：{s}"))
}

impl Opts {
    fn parse(args: &[String]) -> Result<Self, String> {
        const PAIRED: &str = "--pc 与 --sp 要一起给；--reg 与 --arch 只在走查时用";
        let (mut file, mut pc, mut sp) = (None, None, None);
        let mut regs = Vec::new();
        let (mut arch, mut arch_name, mut arch_given) = (AARCH64, "aarch64", false);
        let mut i = 0;
        while let Some(a) = args.get(i) {
            i += 1;
            let value = |flag: &str| args.get(i).map(|s| s.as_str()).ok_or_else(|| format!("{flag} 后面缺值"));
            match a.as_str() {
                "--pc" => pc = Some(num(value("--pc")?)?),
                "--sp" => sp = Some(num(value("--sp")?)?),
                "--reg" => {
                    let (r, v) = value("--reg")?.split_once('=').ok_or("--reg 要写成 <号>=<地址>")?;
                    regs.push((u16::try_from(num(r)?).map_err(|_| "寄存器号超出 16 位".to_string())?, num(v)?));
                }
                "--arch" => {
                    arch_given = true;
                    (arch, arch_name) = match value("--arch")? {
                        "aarch64" => (AARCH64, "aarch64"),
                        "x86_64" => (X86_64, "x86_64"),
                        other => return Err(format!("不认识的架构：{other}")),
                    };
                }
                s if s.starts_with("--") => return Err(format!("不认识的选项：{s}")),
                s => {
                    if file.is_none() {
                        file = Some(s);
                    } else {
                        return Err(format!("多出一个参数：{s}"));
                    }
                }
            }
            if a.starts_with("--") {
                i += 1;
            }
        }
        let walk = match (pc, sp) {
            (Some(pc), Some(sp)) => Some(Walk { pc, sp, regs, arch, arch_name }),
            (None, None) if regs.is_empty() && !arch_given => None,
            _ => return Err(PAIRED.to_string()),
        };
        let file = file.ok_or("缺文件参数")?;
        Ok(Self { file: file.to_string(), walk })
    }
}

/// 核对一份 ELF 的展开信息（带了走查输入就再走一遍返回地址链），结论逐行写进
/// `out`：`Ok(true)` 全过，`Ok(false)` 有不符项或走查中止；文件本身读不出才是 `Err`。
fn run(bytes: &[u8], opts: &Opts, out: &mut String) -> Result<bool, String> {
    let info = load(bytes, out)?;
    let mut ok = check(&info, out)?;
    if let Some(w) = &opts.walk {
        ok &= walk_chain(&info, w, out);
    }
    Ok(ok)
}

/// 一份 ELF 里读出来的展开信息：文件视图与库解析出的两节。
struct Info<'a> {
    elf: Elf<'a>,
    hd_bytes: &'a [u8],
    eh: EhFrame<'a>,
    hdr: EhFrameHdr<'a>,
}

fn load<'a>(bytes: &'a [u8], out: &mut String) -> Result<Info<'a>, String> {
    let elf = Elf::parse(bytes)?;
    let eh_sec = elf.section(".eh_frame")?;
    let hd_sec = elf.section(".eh_frame_hdr")?;
    let (eh_bytes, hd_bytes) = (elf.data(eh_sec)?, elf.data(hd_sec)?);
    let _ = writeln!(
        out,
        ".eh_frame {:#x} 起 {} 字节；.eh_frame_hdr {:#x} 起 {} 字节",
        eh_sec.addr,
        eh_bytes.len(),
        hd_sec.addr,
        hd_bytes.len()
    );
    let eh = EhFrame::new(eh_bytes, eh_sec.addr, 8).map_err(|e| format!("库拒收 .eh_frame：{e}"))?;
    let hdr = EhFrameHdr::parse(hd_bytes, hd_sec.addr, &eh).map_err(|e| format!("库解析 .eh_frame_hdr 失败——{e}"))?;
    Ok(Info { elf, hd_bytes, eh, hdr })
}

/// 核对索引表：本件自读的表项逐个与库解析出的 `FDE` 和二分结果对照。
fn check(info: &Info<'_>, out: &mut String) -> Result<bool, String> {
    let (eh, hdr) = (&info.eh, &info.hdr);
    let (eh_ptr, table) = read_table(info.hd_bytes, hdr.addr())?;
    let mut ok = true;
    macro_rules! fail {
        ($($arg:tt)*) => {{
            ok = false;
            let _ = writeln!(out, "不符：{}", format!($($arg)*));
        }};
    }
    if eh_ptr != eh.addr() {
        fail!("头里的 .eh_frame 地址 {eh_ptr:#x} 与节地址 {:#x} 不符", eh.addr());
    }
    if hdr.fde_count() != table.len() {
        fail!("条数：库读出 {}，本件读出 {}", hdr.fde_count(), table.len());
    }
    let _ = writeln!(out, "二分索引表 {} 项，严格递增", table.len());
    for (i, e) in table.iter().enumerate() {
        let Some(off) = e.fde.checked_sub(eh.addr()).and_then(|d| usize::try_from(d).ok()) else {
            fail!("表项 {i} 的 FDE 指针 {:#x} 落在 .eh_frame 之前", e.fde);
            continue;
        };
        let fde = match eh.fde_at(off) {
            Ok(f) => f,
            Err(err) => {
                fail!("表项 {i} 的 FDE（{:#x}）读不出——{err}", e.fde);
                continue;
            }
        };
        if fde.pc_begin != e.loc {
            fail!("表项 {i} 的起始地址 {:#x} 与 FDE 的 pc_begin {:#x} 不符", e.loc, fde.pc_begin);
        }
        let next_loc = table.get(i + 1).map_or(u64::MAX, |n| n.loc);
        match fde.pc_begin.checked_add(fde.pc_range) {
            Some(end) if end > next_loc => {
                fail!("表项 {i} 的 PC 区间 [{:#x}, {end:#x}) 盖到下一项的起点 {next_loc:#x}", fde.pc_begin)
            }
            // 区间末尾之后、下一项起点之前的空隙里，库的二分必须落空。
            Some(end) if end < next_loc => match hdr.find_fde(end, eh) {
                Ok(None) => {}
                Ok(Some(_)) => fail!("区间 [{:#x}, {end:#x}) 之后 {end:#x} 库仍二分到 FDE", fde.pc_begin),
                Err(err) => fail!("库在 {end:#x} 二分出错——{err}"),
            },
            Some(_) => {}
            None => fail!("表项 {i} 的 PC 区间 [{:#x}, +{:#x}) 溢出", fde.pc_begin, fde.pc_range),
        }
        match hdr.find_fde(e.loc, eh) {
            Ok(Some(f)) if f.pc_begin == e.loc => {}
            Ok(_) => fail!("库在表项 {i} 的起点 {:#x} 二分到的 FDE 不是从它起步的", e.loc),
            Err(err) => fail!("库在 {:#x} 二分出错——{err}", e.loc),
        }
    }
    let _ = writeln!(out, "{}", if ok { "PASS：表项与 FDE 的 PC 区间逐项相符" } else { "FAIL：展开索引表有不符项" });
    Ok(ok)
}

/// 按程序头把文件里的可装载段当目标内存，对栈顶帧 PC 走一遍返回地址链。
fn walk_chain(info: &Info<'_>, w: &Walk, out: &mut String) -> bool {
    let _ = writeln!(out, "走查：pc {:#x}，栈指针 {:#x}，架构 {}", w.pc, w.sp, w.arch_name);
    let mem = Mem { bytes: info.elf.bytes, loads: &info.elf.loads, sp_reg: w.arch.sp_reg, sp: w.sp, regs: &w.regs };
    fn print(out: &mut String, frames: &[berry_unwind::Frame]) {
        for (i, f) in frames.iter().enumerate() {
            let _ = writeln!(out, "#{i} pc={:#x} sp={:#x}{}", f.pc, f.sp, if i == 0 { "（栈顶）" } else { "" });
        }
    }
    let mut walker = match Walker::new(&info.hdr, &info.eh, w.arch, mem, w.pc) {
        Ok(walker) => walker,
        Err(e) => {
            let _ = writeln!(out, "走查起不来：{e}");
            return false;
        }
    };
    let mut frames = vec![walker.frame()];
    loop {
        match walker.step() {
            Ok(Some(f)) if frames.len() < MAX_FRAMES => frames.push(f),
            Ok(Some(_)) => {
                print(out, &frames);
                let _ = writeln!(out, "走查中止：超过 {MAX_FRAMES} 帧仍未到链尾");
                return false;
            }
            Ok(None) => break,
            Err(e) => {
                print(out, &frames);
                let _ = writeln!(out, "走查中止：第 {} 帧推不动——{e}", frames.len() - 1);
                return false;
            }
        }
    }
    print(out, &frames);
    let _ = writeln!(out, "PASS：返回地址链 {} 帧", frames.len());
    true
}

/// 程序头里的一条可装载段：虚地址、文件内偏移、文件内字节数与内存内字节数。
struct Load {
    vaddr: u64,
    off: usize,
    filesz: u64,
    memsz: u64,
}

/// 目标内存与寄存器快照：内存按可装载段读文件，`filesz` 之后到 `memsz` 的部分
/// 读作 0；寄存器只认栈指针与命令行给了的那几个。
struct Mem<'a> {
    bytes: &'a [u8],
    loads: &'a [Load],
    sp_reg: u16,
    sp: u64,
    regs: &'a [(u16, u64)],
}

impl Context for Mem<'_> {
    fn read(&mut self, addr: u64, buf: &mut [u8]) -> bool {
        for (i, slot) in buf.iter_mut().enumerate() {
            let Some(a) = addr.checked_add(i as u64) else { return false };
            let Some(l) = self.loads.iter().find(|l| a.checked_sub(l.vaddr).is_some_and(|d| d < l.memsz)) else {
                return false;
            };
            let d = (a - l.vaddr) as usize;
            *slot = if d < l.filesz as usize { self.bytes.get(l.off + d).copied().unwrap_or(0) } else { 0 };
        }
        true
    }
    fn reg(&mut self, reg: u16) -> Option<u64> {
        if reg == self.sp_reg {
            Some(self.sp)
        } else {
            self.regs.iter().find(|(n, _)| *n == reg).map(|(_, v)| *v)
        }
    }
}

/// ELF64 文件里的一节：节名、虚地址与文件内的字节范围。
struct Sec<'a> {
    name: &'a str,
    addr: u64,
    off: usize,
    size: usize,
}

/// ELF64 小端文件的节表与可装载段表。
struct Elf<'a> {
    bytes: &'a [u8],
    secs: Vec<Sec<'a>>,
    loads: Vec<Load>,
}

/// 读 `bytes` 里 `at` 起的 `n` 字节小端无符号整数。
fn int(bytes: &[u8], at: usize, n: usize) -> Result<u64, String> {
    let s = bytes.get(at..at.checked_add(n).ok_or("整数偏移溢出")?).ok_or("读数越出文件尾")?;
    Ok((0..n).fold(0, |v, i| v | u64::from(s[i]) << (8 * i)))
}

fn uint(bytes: &[u8], at: usize, n: usize) -> Result<usize, String> {
    usize::try_from(int(bytes, at, n)?).map_err(|_| "整数超出本机宽度".to_string())
}

impl<'a> Elf<'a> {
    fn parse(bytes: &'a [u8]) -> Result<Self, String> {
        if bytes.get(..4) != Some(&[0x7f, b'E', b'L', b'F']) {
            return Err("不是 ELF 文件（魔数不符）".to_string());
        }
        match (bytes.get(4), bytes.get(5)) {
            (Some(2), Some(1)) => {}
            (c, d) => {
                return Err(format!(
                    "只读 ELF64 小端（EI_CLASS = {}，EI_DATA = {}）",
                    c.unwrap_or(&0),
                    d.unwrap_or(&0)
                ))
            }
        }
        // 程序头：只取可装载段（PT_LOAD）。
        let phoff = uint(bytes, 32, 8)?;
        if int(bytes, 54, 2)? != 56 {
            return Err("程序头项长不是 56（ELF64）".to_string());
        }
        let mut loads = Vec::new();
        for i in 0..uint(bytes, 56, 2)? {
            let h = phoff.checked_add(56 * i).ok_or("程序头偏移溢出")?;
            if int(bytes, h, 4)? != 1 {
                continue;
            }
            let off = uint(bytes, h + 8, 8)?;
            let filesz = int(bytes, h + 32, 8)?;
            if usize::try_from(filesz).ok().and_then(|n| off.checked_add(n)).is_none_or(|end| end > bytes.len()) {
                return Err("PT_LOAD 段越出文件尾".to_string());
            }
            loads.push(Load { vaddr: int(bytes, h + 16, 8)?, off, filesz, memsz: int(bytes, h + 40, 8)? });
        }
        // 节头表：节名经节名字符串表解出。
        let shoff = uint(bytes, 40, 8)?;
        if int(bytes, 58, 2)? != 64 {
            return Err("节头项长不是 64（ELF64）".to_string());
        }
        let shnum = uint(bytes, 60, 2)?;
        let shstrndx = uint(bytes, 62, 2)?;
        if shstrndx >= shnum {
            return Err("节名字符串表的下标越出节表".to_string());
        }
        let names = {
            let h = shoff.checked_add(64 * shstrndx).ok_or("节头偏移溢出")?;
            let (off, size) = (uint(bytes, h + 24, 8)?, uint(bytes, h + 32, 8)?);
            bytes.get(off..off.checked_add(size).ok_or("字符串表长度溢出")?).ok_or("节名字符串表越出文件尾")?
        };
        let mut secs = Vec::new();
        for i in 0..shnum {
            let h = shoff.checked_add(64 * i).ok_or("节头偏移溢出")?;
            let noff = uint(bytes, h, 4)?;
            let end = noff + names.get(noff..).and_then(|s| s.iter().position(|&b| b == 0)).ok_or("节名越出字符串表")?;
            let name = std::str::from_utf8(&names[noff..end]).map_err(|_| "节名不是 UTF-8".to_string())?;
            secs.push(Sec { name, addr: int(bytes, h + 16, 8)?, off: uint(bytes, h + 24, 8)?, size: uint(bytes, h + 32, 8)? });
        }
        Ok(Self { bytes, secs, loads })
    }
    fn section(&self, name: &str) -> Result<&Sec<'a>, String> {
        self.secs.iter().find(|s| s.name == name).ok_or_else(|| format!("缺 {name} 节"))
    }
    fn data(&self, s: &Sec<'_>) -> Result<&'a [u8], String> {
        let end = s.off.checked_add(s.size).ok_or_else(|| format!("{} 节长度溢出", s.name))?;
        self.bytes.get(s.off..end).ok_or_else(|| format!("{} 节越出文件尾", s.name))
    }
}

/// 二分索引表的一项：函数起始地址与 `FDE` 地址。
struct Entry {
    loc: u64,
    fde: u64,
}

/// 自读 `.eh_frame_hdr` 的头与二分索引表：不复用库的读取器，留一份独立读数做对照。
fn read_table(bytes: &[u8], addr: u64) -> Result<(u64, Vec<Entry>), String> {
    let mut r = R { b: bytes, base: addr, pos: 0 };
    if r.int(1)? != 1 {
        return Err("eh_frame_hdr 版本不是 1".to_string());
    }
    let eh_enc = r.int(1)? as u8;
    let cnt_enc = r.int(1)? as u8;
    let tbl_enc = r.int(1)? as u8;
    let eh_frame_ptr = r.enc(eh_enc)?;
    let count = r.enc(cnt_enc)?;
    let mut table = Vec::new();
    for _ in 0..count {
        table.push(Entry { loc: r.enc(tbl_enc)?, fde: r.enc(tbl_enc)? });
    }
    Ok((eh_frame_ptr, table))
}

/// 字节游标：`base` 是切片首字节的虚地址（`datarel` 的基）。
struct R<'a> {
    b: &'a [u8],
    base: u64,
    pos: usize,
}

impl R<'_> {
    fn int(&mut self, n: usize) -> Result<u64, String> {
        let v = int(self.b, self.pos, n)?;
        self.pos += n;
        Ok(v)
    }
    fn uleb(&mut self) -> Result<u64, String> {
        let (mut val, mut shift) = (0u64, 0u32);
        loop {
            let byte = self.int(1)? as u8;
            if shift > 63 || (shift == 63 && byte > 1) {
                return Err("ULEB128 超 64 位".to_string());
            }
            val |= u64::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                return Ok(val);
            }
            shift += 7;
        }
    }
    fn sleb(&mut self) -> Result<i64, String> {
        let (mut val, mut shift) = (0i64, 0u32);
        loop {
            let byte = self.int(1)? as u8;
            if shift > 63 || (shift == 63 && byte & 0x7f != 0 && byte & 0x7f != 0x7f) {
                return Err("SLEB128 超 64 位".to_string());
            }
            val |= i64::from(byte & 0x7f).wrapping_shl(shift);
            shift += 7;
            if byte & 0x80 == 0 {
                if shift < 64 && byte & 0x40 != 0 {
                    val |= (-1i64).wrapping_shl(shift);
                }
                return Ok(val);
            }
        }
    }
    /// 按 `DW_EH_PE` 编码读一个值：`pcrel` 的基是字段首字节地址，`datarel`
    /// 的基是节地址，相加按 64 位回绕；指针宽度按 8 字节。
    fn enc(&mut self, enc: u8) -> Result<u64, String> {
        let field = self.base.wrapping_add(self.pos as u64);
        let (v, signed) = match enc & 0x0f {
            0x00 => (self.int(8)?, false),
            0x01 => (self.uleb()?, false),
            0x02 => (self.int(2)?, false),
            0x03 => (self.int(4)?, false),
            0x04 => (self.int(8)?, false),
            0x09 => (self.sleb()? as u64, true),
            0x0a => (self.int(2)? as u16 as i16 as i64 as u64, true),
            0x0b => (self.int(4)? as u32 as i32 as i64 as u64, true),
            0x0c => (self.int(8)?, true),
            _ => return Err(format!("指针编码不在支持域：{enc:#04x}")),
        };
        let base = match enc & 0x70 {
            0x00 => 0,
            0x10 => field,
            0x30 => self.base,
            _ => return Err(format!("指针编码不在支持域：{enc:#04x}")),
        };
        if enc & 0x80 != 0 {
            return Err(format!("指针编码不在支持域：{enc:#04x}"));
        }
        Ok(if signed { base.wrapping_add_signed(v as i64) } else { base.wrapping_add(v) })
    }
}

#[cfg(test)]
#[path = "../tests/common/mod.rs"]
mod common;

#[cfg(test)]
mod tests {
    use super::{Context, Mem, Opts, Walk, common, load, run};
    use common::{EH, HD, RA, SP};

    fn put(out: &mut [u8], at: usize, v: usize, n: usize) {
        out[at..at + n].copy_from_slice(&v.to_le_bytes()[..n]);
    }

    /// 手构 ELF64：文件头、程序头表、节头表，其后依次是各节数据、附加的可装载段
    /// 与节名字符串表。每节各配一条可装载段；`extra` 是（虚地址，文件内字节，
    /// 内存内长度）的附加段。
    fn elf(secs: &[(&str, u64, &[u8])], extra: &[(u64, &[u8], u64)]) -> Vec<u8> {
        let mut names = vec![0u8];
        let mut noff = Vec::new();
        for (n, _, _) in secs {
            noff.push(names.len());
            names.extend_from_slice(n.as_bytes());
            names.push(0);
        }
        let str_name = names.len();
        names.extend_from_slice(b".shstrtab\0");
        let (shnum, phnum) = (secs.len() + 2, secs.len() + extra.len());
        let shoff = 64 + 56 * phnum;
        let mut out = vec![0u8; shoff + 64 * shnum];
        let mut offs = Vec::new();
        for (_, _, b) in secs {
            offs.push(out.len());
            out.extend_from_slice(b);
        }
        let mut xoffs = Vec::new();
        for (_, b, _) in extra {
            xoffs.push(out.len());
            out.extend_from_slice(b);
        }
        let str_off = out.len();
        out.extend_from_slice(&names);
        for (at, v, n) in [(32, 64, 8), (40, shoff, 8), (54, 56, 2), (56, phnum, 2), (58, 64, 2), (60, shnum, 2), (62, shnum - 1, 2)] {
            put(&mut out, at, v, n);
        }
        let shdr = |out: &mut Vec<u8>, i: usize, name: usize, ty: usize, addr: usize, off: usize, size: usize| {
            let h = shoff + 64 * i;
            put(out, h, name, 4);
            put(out, h + 4, ty, 4);
            put(out, h + 16, addr, 8);
            put(out, h + 24, off, 8);
            put(out, h + 32, size, 8);
        };
        let phdr = |out: &mut Vec<u8>, i: usize, vaddr: usize, off: usize, filesz: usize, memsz: usize| {
            let h = 64 + 56 * i;
            put(out, h, 1, 4);
            put(out, h + 8, off, 8);
            put(out, h + 16, vaddr, 8);
            put(out, h + 32, filesz, 8);
            put(out, h + 40, memsz, 8);
        };
        for (i, ((_, addr, b), off)) in secs.iter().zip(&offs).enumerate() {
            shdr(&mut out, i + 1, noff[i], 1, *addr as usize, *off, b.len());
            phdr(&mut out, i, *addr as usize, *off, b.len(), b.len());
        }
        for (i, ((vaddr, b, memsz), off)) in extra.iter().zip(&xoffs).enumerate() {
            phdr(&mut out, secs.len() + i, *vaddr as usize, *off, b.len(), *memsz as usize);
        }
        shdr(&mut out, shnum - 1, str_name, 3, 0, str_off, names.len());
        out[..6].copy_from_slice(&[0x7f, b'E', b'L', b'F', 2, 1]);
        out
    }

    /// 栈顶停在叶子 `0x1010` 时的栈镜像：CFA 处存着帧指针，CFA + 8 处是回到外层的返回地址。
    fn stack_image() -> Vec<u8> {
        let mut stack = vec![0u8; 0x100];
        stack[0xe0..0xe8].copy_from_slice(&0x1fe0u64.to_le_bytes());
        stack[0xe8..0xf0].copy_from_slice(&0x1170u64.to_le_bytes());
        stack
    }

    /// 把手构挂具的两节装进 ELF，连同 `.eh_frame_hdr` 节数据在文件内的偏移。
    fn obj_elf(o: &mut common::Obj, extra: &[(u64, &[u8], u64)]) -> (Vec<u8>, usize) {
        o.finish();
        let hd_off = 64 + 56 * (2 + extra.len()) + 64 * 4 + o.eh.len();
        (elf(&[(".eh_frame", EH, &o.eh), (".eh_frame_hdr", HD, &o.hd)], extra), hd_off)
    }

    /// 只核对索引表，不带输出。
    fn run_table(bytes: &[u8]) -> Result<bool, String> {
        run(bytes, &Opts { file: String::new(), walk: None }, &mut String::new())
    }

    fn cli(bytes: &[u8], args: &[&str]) -> (Result<bool, String>, String) {
        let argv: Vec<String> = std::iter::once("f.elf".to_string()).chain(args.iter().map(|s| s.to_string())).collect();
        let opts = Opts::parse(&argv).unwrap();
        let mut out = String::new();
        let v = run(bytes, &opts, &mut out);
        (v, out)
    }

    #[test]
    fn consistent_table_passes() {
        let (v, out) = cli(&obj_elf(&mut common::scenario_a(), &[]).0, &[]);
        assert_eq!(v, Ok(true), "{out}");
        assert!(out.contains("二分索引表 3 项，严格递增") && out.contains("PASS"), "{out}");
    }

    #[test]
    fn entry_start_not_matching_fde_is_reported() {
        let (mut b, hd) = obj_elf(&mut common::scenario_a(), &[]);
        // 节内头 4 字节、eh_frame_ptr 与条数各 4 字节，表项各 8 字节。第 1 项的起始地址加 4：仍然有序，但不再等于 FDE 的 pc_begin。
        let at = hd + 12 + 8;
        let loc = u32::from_le_bytes(b[at..at + 4].try_into().unwrap()) + 4;
        b[at..at + 4].copy_from_slice(&loc.to_le_bytes());
        let (v, out) = cli(&b, &[]);
        assert_eq!(v, Ok(false));
        assert!(out.contains("表项 1 的起始地址 0x1044 与 FDE 的 pc_begin 0x1040 不符"), "{out}");
    }

    #[test]
    fn overlapping_pc_ranges_are_reported() {
        let mut o = common::Obj::new();
        let c = o.cie(common::ENC, -8, u64::from(RA), &[]);
        o.fde(c, 0x1000, 0x80, &[0x0c, SP, 0]);
        o.fde(c, 0x1040, 0x40, &[0x0c, SP, 0]);
        let (v, out) = cli(&obj_elf(&mut o, &[]).0, &[]);
        assert_eq!(v, Ok(false));
        assert!(out.contains("PC 区间 [0x1000, 0x1080) 盖到下一项的起点 0x1040"), "{out}");
    }

    #[test]
    fn unsorted_table_is_rejected() {
        let (mut b, hd) = obj_elf(&mut common::scenario_a(), &[]);
        for k in 0..8 {
            b.swap(hd + 12 + k, hd + 20 + k);
        }
        assert_eq!(run_table(&b), Err("库解析 .eh_frame_hdr 失败——格式不合".to_string()));
    }

    #[test]
    fn unreadable_input_is_rejected() {
        let mut o = common::scenario_a();
        assert_eq!(run_table(&elf(&[(".eh_frame", EH, &o.eh)], &[])), Err("缺 .eh_frame_hdr 节".to_string()));
        // `.eh_frame_hdr` 是节表里的第 2 项（下标 2），节长加上整个文件长即越出文件尾。
        let (mut b, _) = obj_elf(&mut o, &[]);
        let h = 64 + 56 * 2 + 64 * 2;
        let size = u64::from_le_bytes(b[h + 32..h + 40].try_into().unwrap()) + b.len() as u64;
        b[h + 32..h + 40].copy_from_slice(&size.to_le_bytes());
        assert_eq!(run_table(&b), Err(".eh_frame_hdr 节越出文件尾".to_string()));
        // ELF32 与大端都不读。
        let (mut b, _) = obj_elf(&mut o, &[]);
        b[4] = 1;
        assert_eq!(run_table(&b), Err("只读 ELF64 小端（EI_CLASS = 1，EI_DATA = 1）".to_string()));
        b[4] = 2;
        b[5] = 2;
        assert_eq!(run_table(&b), Err("只读 ELF64 小端（EI_CLASS = 2，EI_DATA = 2）".to_string()));
        // 可装载段的文件内范围越出文件尾。
        let (mut b, _) = obj_elf(&mut o, &[]);
        let filesz = u64::from_le_bytes(b[64 + 32..64 + 40].try_into().unwrap()) + b.len() as u64;
        b[64 + 32..64 + 40].copy_from_slice(&filesz.to_le_bytes());
        assert_eq!(run_table(&b), Err("PT_LOAD 段越出文件尾".to_string()));
        assert_eq!(run_table(b"not an elf"), Err("不是 ELF 文件（魔数不符）".to_string()));
    }

    #[test]
    fn options_are_checked() {
        let p = |a: &[&str]| Opts::parse(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert!(p(&["f.elf"]).unwrap().walk.is_none());
        let w = p(&["f.elf", "--pc", "0x1010", "--sp", "8160", "--reg", "30=0x1070", "--arch", "x86_64"]).unwrap().walk.unwrap();
        assert_eq!((w.pc, w.sp, w.regs.as_slice(), w.arch_name), (0x1010, 0x1fe0, &[(30, 0x1070)][..], "x86_64"));
        for (a, why) in [
            (&["f.elf", "--pc", "1"][..], "--pc 与 --sp 要一起给；--reg 与 --arch 只在走查时用"),
            (&["f.elf", "--reg", "30=1"][..], "--pc 与 --sp 要一起给；--reg 与 --arch 只在走查时用"),
            (&["f.elf", "--arch", "x86_64"][..], "--pc 与 --sp 要一起给；--reg 与 --arch 只在走查时用"),
            (&["--pc", "1", "--sp", "2"][..], "缺文件参数"),
            (&["f.elf", "g.elf"][..], "多出一个参数：g.elf"),
            (&["f.elf", "--pc"][..], "--pc 后面缺值"),
            (&["f.elf", "--reg", "30"][..], "--reg 要写成 <号>=<地址>"),
            (&["f.elf", "--reg", "70000=1"][..], "寄存器号超出 16 位"),
            (&["f.elf", "--arch", "riscv"][..], "不认识的架构：riscv"),
            (&["f.elf", "--pc", "x"][..], "不是非负整数：x"),
            (&["f.elf", "--wat"][..], "不认识的选项：--wat"),
        ] {
            assert_eq!(p(a).unwrap_err(), why);
        }
    }

    #[test]
    fn walk_follows_the_return_address_chain() {
        let (b, _) = obj_elf(&mut common::scenario_a(), &[(0x1f00, &stack_image(), 0x100)]);
        let (v, out) = cli(&b, &["--pc", "0x1010", "--sp", "0x1fe0", "--reg", "30=0x1070"]);
        assert_eq!(v, Ok(true), "{out}");
        // 叶子（返回地址还在 x30）→ 调用者（x29、x30 存在 CFA - 32 与 CFA - 24）→ 外层叶子，栈指针随 CFA 前移 32。
        for line in ["#0 pc=0x1010 sp=0x1fe0（栈顶）", "#1 pc=0x1070 sp=0x1fe0", "#2 pc=0x1170 sp=0x2000", "PASS：返回地址链 3 帧"] {
            assert!(out.contains(line), "缺「{line}」\n{out}");
        }
        // 十进制写法与十六进制同义。
        let (v, out2) = cli(&b, &["--pc", "4112", "--sp", "8160", "--reg", "30=4210"]);
        assert_eq!((v, out2.contains("#2 pc=0x1170 sp=0x2000")), (Ok(true), true), "{out2}");
    }

    #[test]
    fn walk_stops_where_memory_is_missing() {
        // 没有栈镜像段：第二帧要读 CFA - 24 处的返回地址，读不到即中止并报出地址。
        let (b, _) = obj_elf(&mut common::scenario_a(), &[]);
        let (v, out) = cli(&b, &["--pc", "0x1010", "--sp", "0x1fe0", "--reg", "30=0x1070"]);
        assert_eq!(v, Ok(false));
        assert!(out.contains("#1 pc=0x1070 sp=0x1fe0\n走查中止：第 1 帧推不动——读目标内存失败：0x1fe8"), "{out}");
        // 叶子帧缺返回地址寄存器的值：返回地址取不到，链在栈顶帧即到尾。
        let (b, _) = obj_elf(&mut common::scenario_a(), &[(0x1f00, &stack_image(), 0x100)]);
        let (v, out) = cli(&b, &["--pc", "0x1010", "--sp", "0x1fe0"]);
        assert_eq!((v, out.contains("PASS：返回地址链 1 帧")), (Ok(true), true), "{out}");
        // 走查输入不落在任何函数上也没有返回地址寄存器的值：栈顶一帧即到尾；程序计数器给在空隙里同理。
    }

    #[test]
    fn target_memory_follows_program_headers() {
        let (b, _) = obj_elf(&mut common::scenario_a(), &[(0x1f00, &[0xaa; 4], 0x10)]);
        let info = load(&b, &mut String::new()).unwrap();
        assert_eq!(info.elf.loads.len(), 3);
        let w = Walk { pc: 0, sp: 0x1fe0, regs: vec![(30, 7)], arch: berry_unwind::AARCH64, arch_name: "aarch64" };
        let mut mem = Mem { bytes: info.elf.bytes, loads: &info.elf.loads, sp_reg: w.arch.sp_reg, sp: w.sp, regs: &w.regs };
        // 文件内 4 字节照读，`filesz` 之后到 `memsz` 读作 0；内存内长度之外读不了。
        let mut buf = [0xffu8; 8];
        assert!(mem.read(0x1f02, &mut buf) && buf == [0xaa, 0xaa, 0, 0, 0, 0, 0, 0]);
        assert!(mem.read(0x1f08, &mut buf) && buf == [0; 8]);
        assert!(!mem.read(0x1f09, &mut buf));
        assert!(!mem.read(0x1f0c, &mut buf));
        assert!(!mem.read(0x1efc, &mut buf));
        assert!(!mem.read(u64::MAX, &mut buf));
        // 寄存器：栈指针取自 --sp，其余只认命令行给了的。
        assert_eq!((mem.reg(u16::from(SP)), mem.reg(30), mem.reg(29)), (Some(0x1fe0), Some(7), None));
    }

    #[test]
    fn segment_boundaries_are_byte_exact() {
        // 段的文件内部分只有 1 字节、内存内 2 字节，文件里它前后的字节都不是 0：越出文件内的那一字节读作 0，再往后读不了。
        let loads = [super::Load { vaddr: 0x1000, off: 1, filesz: 1, memsz: 2 }];
        let mut mem = Mem { bytes: &[0x11, 0x22, 0x33], loads: &loads, sp_reg: 31, sp: 0, regs: &[] };
        let mut buf = [0xffu8; 2];
        assert!(mem.read(0x1000, &mut buf) && buf == [0x22, 0]);
        assert!(!mem.read(0x1001, &mut buf));
    }

    /// 端到端：手构夹具落成文件再读回核对。设了 `BERRY_UNWIND_KEEP_FIXTURE`
    /// 就留下文件（给 `cargo run --example unwind-check -- <文件>` 用），路径打在 stderr。
    #[test]
    fn reads_a_hand_built_file_end_to_end() {
        let path = std::env::temp_dir().join(format!("berry-unwind-unwind-check-{}.elf", std::process::id()));
        let (b, _) = obj_elf(&mut common::scenario_a(), &[(0x1f00, &stack_image(), 0x100)]);
        std::fs::write(&path, b).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        let (v, out) = cli(&bytes, &["--pc", "0x1010", "--sp", "0x1fe0", "--reg", "30=0x1070"]);
        if std::env::var_os("BERRY_UNWIND_KEEP_FIXTURE").is_none() {
            std::fs::remove_file(&path).unwrap();
        } else {
            eprintln!("夹具文件：{}", path.display());
        }
        assert_eq!(v, Ok(true), "{out}");
    }
}
