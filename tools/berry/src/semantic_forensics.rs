//! 在线语义执行取证（总纲轮 05）：一次显式点击后的三面证据链。
//!
//! 点击的「发送成功」只证明宿主把指针事件写进了 RFB——不是执行。本模块在
//! 点击后收三面证据：客机状态（串口新鲜标记——字节偏移后的新行，旧行重放
//! 不算）、新帧（控制端截图取帧——取不到帧即缺帧）、像素（点击前后截图字节
//! 差异——无差异即旧帧重放或无视觉效果）。三面齐绿才判「已确认」；否则按
//! 证据面分型判红：`sent-only`（仅发送成功）、`replay`（旧证据重放——标记在
//! 偏移前已存在且无新行）、`missing-frame`（缺帧——控制端取不到新帧）、
//! `pixel-unchanged`（像素面无变化）。
//!
//! 与 `semantic-tap` 的分工：tap 是坐标层单发（guest_confirmed 恒 false 的
//! 诚实占位）；本命令把同一发点击钉到可机检的证据链上。

use crate::commands::find_run;
use crate::control;
use crate::error::{BerryError, Result};
use crate::semantic_tap::{configured_screen, plan};
use crate::semantic_snapshot;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// 串口新鲜标记判定结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FreshMarker {
    /// 偏移之后出现了含标记的新行。
    Fresh,
    /// 偏移之前已有该标记且之后无新行——旧证据重放。
    Replay,
    /// 截止时刻无该标记（新旧行都没有）。
    Missing,
}

/// 轮询 `<run>/serial.log`：以进入时的字节偏移为界，等待含 `marker` 的新行。
///
/// 轮询间隔 50 ms；返回三态（新鲜/重放/缺席）。重放与缺席的区分是「仅发送
/// 成功」与「旧证据骗过朴素检查」的分型依据。
pub(crate) fn wait_fresh_marker(
    serial: &Path,
    marker: &str,
    timeout_ms: u64,
    offset: u64,
) -> FreshMarker {
    let offset = offset as usize;
    let stale = std::fs::read(serial)
        .map(|b| {
            let end = offset.min(b.len());
            String::from_utf8_lossy(&b[..end]).contains(marker)
        })
        .unwrap_or(false);
    let deadline = Instant::now() + Duration::from_millis(timeout_ms.max(50));
    loop {
        if let Ok(mut f) = std::fs::File::open(serial) {
            use std::io::{Read, Seek, SeekFrom};
            if f.seek(SeekFrom::Start(offset as u64)).is_ok() {
                let mut tail = String::new();
                if f.read_to_string(&mut tail).is_ok() && tail.contains(marker) {
                    return FreshMarker::Fresh;
                }
            }
        }
        if Instant::now() >= deadline {
            return if stale { FreshMarker::Replay } else { FreshMarker::Missing };
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// 三面证据 + 分型（`berry tap-forensics` 的执行体）。
#[allow(clippy::too_many_arguments)]
pub fn run(
    id: Option<&str>,
    input: &Path,
    expect: &Path,
    node_id: u32,
    marker: &str,
    timeout_ms: u64,
    settle_ms: u64,
    json_mode: bool,
) -> Result<()> {
    let run: PathBuf = find_run(id)?;
    let (records, _) = semantic_snapshot::load(input, Some(expect))?;
    let screen = configured_screen(&run)?;
    let (x, y) = plan(&records, node_id, screen)?;

    // ① 前置证据：串口字节偏移（**点击前**取——取证面以动作为界，不是以
    // 断言时刻为界：点击后的新行才算客机确认，之前的历史一律旧证据）+ 点击前像素。
    let serial = run.join("serial.log");
    let offset = std::fs::metadata(&serial).map(|m| m.len()).unwrap_or(0);
    let pre_png = run.join("forensics-pre.png");
    control::request(
        &run,
        "screenshot",
        json!({"out": pre_png.display().to_string(), "settle_ms": settle_ms}),
    )?;
    let pre_bytes = std::fs::read(&pre_png)
        .map_err(|e| BerryError::device(format!("tap-forensics: read pre png: {e}")))?;

    // ② 发送面：control tap（成功仅证写出——不是执行）。
    control::request(&run, "tap", json!({"x": x, "y": y}))?;

    // ③ 客机状态面：新鲜串口标记（以点击前偏移为界）。
    let fresh = wait_fresh_marker(&serial, marker, timeout_ms, offset);

    // ④ 新帧面 + 像素面：点击后截图（控制端取帧），与前置像素比对。
    let post_png = run.join("forensics-post.png");
    let frame = control::request(
        &run,
        "screenshot",
        json!({"out": post_png.display().to_string(), "settle_ms": settle_ms}),
    )
    .ok()
    .and_then(|_| std::fs::read(&post_png).ok());
    let pixel_changed = frame.as_ref().map(|b| b != &pre_bytes[..]);

    let (verdict, classification, code) = match (fresh, pixel_changed) {
        (FreshMarker::Fresh, Some(true)) => ("confirmed", "confirmed", 0),
        (FreshMarker::Fresh, None) => ("red", "missing-frame", 8),
        (FreshMarker::Fresh, Some(false)) => ("red", "pixel-unchanged", 8),
        (FreshMarker::Replay, _) => ("red", "replay", 8),
        (FreshMarker::Missing, _) => ("red", "sent-only", 8),
    };
    let receipt = json!({
        "v": 1, "t": "tap_forensics", "schema": "berry.tap-forensics.v1",
        "run": run, "node_id": node_id, "x": x, "y": y, "marker": marker,
        "sent": true, "marker_fresh": fresh == FreshMarker::Fresh,
        "marker_replay": fresh == FreshMarker::Replay,
        "frame": pixel_changed.is_some(), "pixel_changed": pixel_changed,
        "verdict": verdict, "classification": classification,
    });
    if json_mode {
        println!("{receipt}");
    } else {
        println!(
            "tap-forensics {verdict} ({classification}): run={} node={node_id} x={x} y={y}",
            run.display()
        );
    }
    if code != 0 {
        return Err(BerryError::new(
            code,
            format!("tap-forensics: {classification}（三面证据未齐——不发送当执行）"),
        )
        .with_hint(match classification {
            "replay" => "标记在点击前已存在且无新行：旧证据重放，不算客机确认",
            "sent-only" => "指针事件已写出但客机无新串口标记：仅发送成功，不算执行",
            "missing-frame" => "点击后控制端取不到新帧：缺帧",
            _ => "像素面无变化：旧帧或点击无视觉效果",
        }));
    }
    Ok(())
}
