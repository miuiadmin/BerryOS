//! 官方一致性测试：`BidiTest.txt` 与 `BidiCharacterTest.txt`（Unicode 18.0.0 的 `UCD.zip`，从入库原包里读）。
//!
//! 类别表与括号表由这里自己从原包的 `DerivedBidiClass.txt` 与 `BidiBrackets.txt` 解析——与生成物各走各的路，
//! 数据面的生成物错了，这里也量得出来。原包在 `../berry-ucd/UCD-18.0.0.zip`，经 python3 的 `zipfile` 取成员
//! （python3 是仓规的地板件）；取不到就红，不跳过——基准缺席记未验，不记过。
//!
//! 比的级是 L1 之后的（两份文件都把整段输入当一行）；重排只在 X9 没撤掉的字符上比。
//! P1（分段）、L3、L4 不在测试范围内（两份文件的头注都这么说）。

use std::collections::HashMap;
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex, OnceLock};

use berry_bidi::{line_levels, reorder, resolve, BidiClass, Bracket, CharProps, ParaDir, REMOVED};

/// 两份文件的行数与括号表的条数，钉的是 18.0.0 这一份；对不上说明原包换了。
const BIDI_TEST_DATA_LINES: u32 = 490_846;
const BIDI_CHARACTER_TEST_ROWS: u32 = 91_707;
const BIDI_BRACKETS_ENTRIES: usize = 130;

/// 从原包里取一个成员，取过一次就记住。
fn member(name: &str) -> Arc<Vec<u8>> {
    static CACHE: OnceLock<Mutex<HashMap<String, Arc<Vec<u8>>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let mut cache = cache.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(data) = cache.get(name) {
        return Arc::clone(data);
    }
    let zip = Path::new(env!("CARGO_MANIFEST_DIR")).join("../berry-ucd/UCD-18.0.0.zip");
    const PY: &str = "import sys, zipfile\nsys.stdout.buffer.write(zipfile.ZipFile(sys.argv[1]).read(sys.argv[2]))\n";
    let out = Command::new("python3")
        .args(["-I", "-c", PY])
        .arg(&zip)
        .arg(name)
        .output()
        .unwrap_or_else(|e| panic!("起不了 python3（仓规的地板件）：{e}"));
    assert!(out.status.success(), "取不出原包成员 {name}：{}", String::from_utf8_lossy(&out.stderr));
    let data = Arc::new(out.stdout);
    cache.insert(name.to_string(), Arc::clone(&data));
    data
}

fn text_of(name: &str) -> String {
    String::from_utf8(member(name).to_vec()).expect("原包成员须是 UTF-8")
}

/// `起(..止)` 形的字段。
fn cp_range(field: &str) -> (usize, usize) {
    match field.split_once("..") {
        Some((a, b)) => (usize::from_str_radix(a, 16).unwrap(), usize::from_str_radix(b, 16).unwrap()),
        None => {
            let a = usize::from_str_radix(field, 16).unwrap();
            (a, a)
        }
    }
}

/// 去注释、去空行后的分号字段。
fn fields(line: &str) -> Option<Vec<&str>> {
    let body = line.split('#').next().unwrap().trim();
    (!body.is_empty()).then(|| body.split(';').map(str::trim).collect())
}

/// 类别表：每个码点的类别序号，从原包的 `DerivedBidiClass.txt` 解析（`# @missing` 行给缺省值，排在数据行前面）。
fn class_table() -> Vec<u8> {
    let mut by_name = HashMap::new();
    for (i, class) in BidiClass::ALL.iter().enumerate() {
        by_name.insert(class.short_name(), i as u8);
        by_name.insert(class.long_name(), i as u8);
    }
    let mut table = vec![0xFFu8; 0x110000];
    for line in text_of("extracted/DerivedBidiClass.txt").lines() {
        let body = line.strip_prefix("# @missing:").unwrap_or(line);
        if let Some(f) = fields(body) {
            let (lo, hi) = cp_range(f[0]);
            table[lo..=hi].fill(by_name[f[1]]);
        }
    }
    assert!(table.iter().all(|&v| v != 0xFF), "类别表有没填到的码点");
    table
}

/// 括号表：码点 → (配对的另一半, 是不是左括号)。
fn bracket_table() -> HashMap<u32, (u32, bool)> {
    let mut map = HashMap::new();
    for line in text_of("BidiBrackets.txt").lines() {
        if let Some(f) = fields(line) {
            let cp = u32::from_str_radix(f[0], 16).unwrap();
            map.insert(cp, (u32::from_str_radix(f[1], 16).unwrap(), f[2] == "o"));
        }
    }
    assert_eq!(map.len(), BIDI_BRACKETS_ENTRIES, "BidiBrackets.txt 的条数变了，原包不是钉住的那份？");
    map
}

fn class_of(name: &str) -> BidiClass {
    let i = BidiClass::SHORT_NAMES.iter().position(|&s| s == name).unwrap_or_else(|| panic!("不认识的类别名 {name}"));
    BidiClass::ALL[i]
}

/// 对账：过数、败数，外加头几条败例。
#[derive(Default)]
struct Tally {
    cases: u32,
    level_fail: u32,
    order_fail: u32,
    para_fail: u32,
    examples: Vec<String>,
}

impl Tally {
    fn note(&mut self, detail: String) {
        if self.examples.len() < 12 {
            self.examples.push(detail);
        }
    }

    fn failures(&self) -> u32 {
        self.level_fail + self.order_fail + self.para_fail
    }

    fn report(&self, what: &str) {
        eprintln!("{what}：{} 例，级错 {}、序错 {}、段落级错 {}", self.cases, self.level_fail, self.order_fail, self.para_fail);
        for e in &self.examples {
            eprintln!("    {e}");
        }
    }
}

/// 逐例复用的缓冲。
#[derive(Default)]
struct Buffers {
    levels: Vec<u8>,
    final_levels: Vec<u8>,
    scratch: Vec<u32>,
    order: Vec<u32>,
}

fn show(levels: &[u8]) -> String {
    levels.iter().map(|&l| if l == REMOVED { "x".to_string() } else { l.to_string() }).collect::<Vec<_>>().join(" ")
}

/// 跑一例：解析、比级（L1 之后的）、重排、比序。
fn run_case(
    b: &mut Buffers,
    props: &[CharProps],
    para: ParaDir,
    want_para: Option<u8>,
    want_levels: &[Option<u8>],
    want_order: &[usize],
    tag: &str,
    tally: &mut Tally,
) {
    let n = props.len();
    tally.cases += 1;
    b.levels.clear();
    b.levels.resize(n, 0);
    b.scratch.resize(berry_bidi::scratch_words(n), 0);
    let para_level = match resolve(props, para, &mut b.levels, &mut b.scratch) {
        Ok(level) => level,
        Err(e) => {
            tally.para_fail += 1;
            tally.note(format!("{tag}：resolve 报错 {e}"));
            return;
        }
    };
    if let Some(want) = want_para {
        if want != para_level {
            tally.para_fail += 1;
            tally.note(format!("{tag}：段落级得 {para_level}，应为 {want}"));
        }
    }
    b.final_levels.clear();
    b.final_levels.resize(n, 0);
    if let Err(e) = line_levels(&b.levels, props, para_level, 0..n, &mut b.final_levels) {
        tally.level_fail += 1;
        tally.note(format!("{tag}：line_levels 报错 {e}"));
        return;
    }
    let levels_ok = want_levels.len() == n
        && (0..n).all(|i| match want_levels[i] {
            Some(want) => b.final_levels[i] == want,
            None => b.final_levels[i] == REMOVED,
        });
    if !levels_ok {
        tally.level_fail += 1;
        let want: Vec<String> = want_levels.iter().map(|w| w.map(|v| v.to_string()).unwrap_or_else(|| "x".into())).collect();
        tally.note(format!("{tag}：级得 {}，应为 {}", show(&b.final_levels), want.join(" ")));
        return;
    }
    b.order.clear();
    b.order.resize(n, 0);
    if let Err(e) = reorder(&b.levels, props, para_level, 0..n, &mut b.order) {
        tally.order_fail += 1;
        tally.note(format!("{tag}：reorder 报错 {e}"));
        return;
    }
    let got: Vec<usize> = b.order[..n].iter().map(|&i| i as usize).filter(|&i| b.levels[i] != REMOVED).collect();
    if got != want_order {
        tally.order_fail += 1;
        tally.note(format!("{tag}：序得 {got:?}，应为 {want_order:?}"));
    }
}

#[test]
fn bidi_test() {
    let classes = class_table();
    // BidiTest.txt 的输入是类别序列，不是字符：拿一个没有括号的占位码点装类别。
    let holder = '\u{10FFFE}';
    assert_eq!(classes[holder as usize], BidiClass::BN as u8, "占位码点须是边界中性、没有括号");
    let mut b = Buffers::default();
    let mut props: Vec<CharProps> = Vec::new();
    let (mut want_levels, mut want_order): (Vec<Option<u8>>, Vec<usize>) = (Vec::new(), Vec::new());
    let mut tally = Tally::default();
    let mut data_lines = 0u32;
    for line in text_of("BidiTest.txt").lines() {
        if let Some(rest) = line.strip_prefix("@Levels:") {
            want_levels = rest.split_whitespace().map(|t| t.parse::<u8>().ok()).collect();
        } else if let Some(rest) = line.strip_prefix("@Reorder:") {
            want_order = rest.split_whitespace().map(|t| t.parse::<usize>().unwrap()).collect();
        } else if line.starts_with('#') || line.starts_with('@') || line.trim().is_empty() {
            continue;
        } else {
            let (input, bits) = line.split_once(';').unwrap();
            props.clear();
            props.extend(input.split_whitespace().map(|name| CharProps::new(holder, class_of(name))));
            let bits = bits.trim().parse::<u32>().unwrap();
            data_lines += 1;
            // 位 1 是按首强字符定段落方向（没有强字符取左到右），位 2 是左到右，位 4 是右到左。
            for (bit, para) in [(1, ParaDir::Auto), (2, ParaDir::Ltr), (4, ParaDir::Rtl)] {
                if bits & bit != 0 {
                    run_case(&mut b, &props, para, None, &want_levels, &want_order, &format!("BidiTest「{input}」方向位 {bit}"), &mut tally);
                }
            }
        }
    }
    tally.report("BidiTest.txt");
    eprintln!("BidiTest.txt：数据行 {data_lines}");
    assert_eq!(data_lines, BIDI_TEST_DATA_LINES, "BidiTest.txt 的数据行数变了，原包不是钉住的那份？");
    assert_eq!(tally.failures(), 0, "BidiTest.txt 有不过的");
}

#[test]
fn bidi_character_test() {
    let classes = class_table();
    let brackets = bracket_table();
    let mut b = Buffers::default();
    let mut props: Vec<CharProps> = Vec::new();
    let mut tally = Tally::default();
    let mut rows = 0u32;
    for line in text_of("BidiCharacterTest.txt").lines() {
        let Some(f) = fields(line) else {
            continue;
        };
        assert_eq!(f.len(), 5, "BidiCharacterTest.txt 的一行须五列：{line}");
        rows += 1;
        props.clear();
        props.extend(f[0].split_whitespace().map(|t| {
            let cp = u32::from_str_radix(t, 16).unwrap();
            let bracket = match brackets.get(&cp) {
                Some((pair, true)) => Bracket::Open(*pair),
                Some((pair, false)) => Bracket::Close(*pair),
                None => Bracket::None,
            };
            CharProps {
                cp: char::from_u32(cp).expect("测试文件里不该有代理码点"),
                class: BidiClass::from_index(classes[cp as usize]).unwrap(),
                bracket,
            }
        }));
        let para = match f[1] {
            "0" => ParaDir::Ltr,
            "1" => ParaDir::Rtl,
            "2" => ParaDir::Auto,
            other => panic!("不认识的段落方向 {other}"),
        };
        let want_levels: Vec<Option<u8>> = f[3].split_whitespace().map(|t| t.parse::<u8>().ok()).collect();
        let want_order: Vec<usize> = f[4].split_whitespace().map(|t| t.parse::<usize>().unwrap()).collect();
        assert_eq!(want_levels.len(), props.len(), "{line}");
        run_case(&mut b, &props, para, Some(f[2].parse().unwrap()), &want_levels, &want_order, &format!("BidiCharacterTest「{line}」"), &mut tally);
    }
    tally.report("BidiCharacterTest.txt");
    eprintln!("BidiCharacterTest.txt：{rows} 行");
    assert_eq!(rows, BIDI_CHARACTER_TEST_ROWS, "BidiCharacterTest.txt 的行数变了，原包不是钉住的那份？");
    assert_eq!(tally.failures(), 0, "BidiCharacterTest.txt 有不过的");
}
