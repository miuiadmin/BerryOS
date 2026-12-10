//! 出表件（宿主，特性 `bake`）：一份时区数据快照 → 读面的表。
//!
//! 用法：`cargo run -p berry-tzdb --features bake --bin tzdb-bake -- <快照 .tar> <输出 .bin>`
//!
//! 快照里除 `+VERSION`、`iso3166.tab`、`zone.tab` 三份文本，其余成员都当 TZif 时区读；哪一个
//! 读不动就报那个成员的名字并退出非零。输出先写 `<输出>.tmp` 再改名，半截的表不会顶替入库的
//! 那一份。标准输出打一行读数。

use std::env;
use std::fs;
use std::process::ExitCode;

use berry_tzdb::bake::{emit, parse_tzif, BakeError, Tar};

const TEXT: [&[u8]; 3] = [b"+VERSION", b"iso3166.tab", b"zone.tab"];

fn run() -> Result<(), String> {
    let args: Vec<String> = env::args().skip(1).collect();
    let [snapshot, out] = &args[..] else {
        return Err("用法：tzdb-bake <快照 .tar> <输出 .bin>".into());
    };
    let data = fs::read(snapshot).map_err(|e| format!("读不了快照 {snapshot}：{e}"))?;
    let tar = Tar::new(&data).map_err(|e| format!("快照 {snapshot}：{e}"))?;
    let mut zones = Vec::new();
    let mut version = String::new();
    for entry in tar.entries() {
        let (name, body) = entry.map_err(|e| format!("快照 {snapshot}：{e}"))?;
        let shown = String::from_utf8_lossy(&name).into_owned();
        if name == b"+VERSION" {
            version = String::from_utf8_lossy(body).into_owned();
        } else if TEXT.contains(&name.as_slice()) {
            // berry-locale 的生成器读，这里跳过。
        } else if body.starts_with(b"TZif") {
            let z = parse_tzif(&name, body).map_err(|e: BakeError| format!("时区 {shown}：{e}"))?;
            zones.push(z);
        } else {
            return Err(format!("快照 {snapshot} 里有意外的成员 {shown}（不是 TZif，也不是三份文本）"));
        }
    }
    if version.trim().is_empty() {
        return Err(format!("快照 {snapshot} 没有 +VERSION"));
    }
    let (table, stats) = emit(&mut zones, &version).map_err(|e| format!("出表：{e}"))?;
    let tmp = format!("{out}.tmp");
    fs::write(&tmp, &table).map_err(|e| format!("写不了 {tmp}：{e}"))?;
    fs::rename(&tmp, out).map_err(|e| format!("改名到 {out} 失败：{e}"))?;
    // 自己读回来一遍：出表件交出去之前，读面得认这张表。
    let bytes = fs::read(out).map_err(|e| e.to_string())?;
    let check = berry_tzdb::Tzdb::parse(&bytes).map_err(|e| format!("读面不认刚写出的表：{e:?}"))?;
    println!(
        "tzdb-bake: version={} zones={} tables={} transitions={} used={} bytes={}",
        version.trim(),
        stats.zones,
        stats.tables,
        stats.transitions,
        stats.used,
        stats.total
    );
    if check.zone_count() != stats.zones || check.table_bytes() != stats.total {
        return Err("读回来的时区数或字节数与出表的不符".into());
    }
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("tzdb-bake: {e}");
            ExitCode::FAILURE
        }
    }
}
