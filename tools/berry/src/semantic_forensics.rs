//! 在线语义执行取证（总纲轮 05）：一次显式点击后的三面证据链。
//!
//! 点击的「发送成功」只证明宿主把指针事件写进了 RFB——不是执行。本模块在
//! 点击后收三面证据：客机状态（串口新鲜标记——字节偏移后的新行，旧行重放
//! 不算）、新帧（控制端截图取帧——取不到帧即缺帧）、像素（点击前后解码行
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

/// Marker text is a line-local witness. Empty markers match every byte, and a
/// marker containing a line break could stitch unrelated records together.
pub(crate) fn validate_marker(marker: &str) -> Result<()> {
    if marker.trim().is_empty() || marker.chars().any(char::is_control) {
        return Err(BerryError::protocol(
            "semantic evidence marker must be non-empty and single-line",
        ));
    }
    Ok(())
}

fn line_contains_marker(line: &[u8], marker: &[u8]) -> bool {
    !marker.is_empty() && line.windows(marker.len()).any(|window| window == marker)
}

/// Search only complete, newline-terminated lines. A whole-tail `contains`
/// would accept an in-flight line or a marker spanning two records.
fn complete_line_has_marker<F>(bytes: &[u8], marker: &[u8], accept: &F) -> bool
where
    F: Fn(&[u8]) -> bool,
{
    bytes.split_inclusive(|&byte| byte == b'\n').any(|line| {
        line.last() == Some(&b'\n')
            && accept(&line[..line.len() - 1])
            && line_contains_marker(&line[..line.len() - 1], marker)
    })
}

pub(crate) fn fresh_lines(bytes: &[u8], offset: usize) -> &[u8] {
    let end = offset.min(bytes.len());
    // If the operation starts in the middle of an existing line, discard that
    // line's remainder. Only a line fully written after the boundary is fresh.
    let mut tail = &bytes[end..];
    if end > 0 && bytes[end - 1] != b'\n' {
        let Some(newline) = tail.iter().position(|&byte| byte == b'\n') else {
            return &[];
        };
        tail = &tail[newline + 1..];
    }
    tail
}

fn marker_state<F>(bytes: &[u8], marker: &[u8], offset: usize, accept: &F) -> (bool, bool)
where
    F: Fn(&[u8]) -> bool,
{
    let stale = complete_line_has_marker(&bytes[..offset.min(bytes.len())], marker, accept);
    (stale, complete_line_has_marker(fresh_lines(bytes, offset), marker, accept))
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
    wait_fresh_marker_filtered(serial, marker, timeout_ms, offset, |_| true)
}

/// Variant used when a caller has a second operation-specific receipt in the
/// same serial stream. The predicate is applied to complete lines before the
/// marker match, so one receipt cannot double as another evidence face.
pub(crate) fn wait_fresh_marker_filtered<F>(
    serial: &Path,
    marker: &str,
    timeout_ms: u64,
    offset: u64,
    accept_line: F,
) -> FreshMarker
where
    F: Fn(&[u8]) -> bool,
{
    let offset = offset as usize;
    let marker = marker.as_bytes();
    let stale = std::fs::read(serial)
        .map(|bytes| marker_state(&bytes, marker, offset, &accept_line).0)
        .unwrap_or(false);
    let deadline = Instant::now() + Duration::from_millis(timeout_ms.max(50));
    loop {
        if let Ok(bytes) = std::fs::read(serial) {
            if complete_line_has_marker(fresh_lines(&bytes, offset), marker, &accept_line) {
                return FreshMarker::Fresh;
            }
        }
        if Instant::now() >= deadline {
            return if stale { FreshMarker::Replay } else { FreshMarker::Missing };
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Never take evidence from an old `*-post.png` when control only ACKs the
/// request. Reserve a new file and publish the conventional name on success.
pub(crate) fn capture(
    run: &Path,
    name: &str,
    screen: (u32, u32),
    settle_ms: u64,
) -> Result<[u8; 32]> {
    let tmp = run.join(format!(".{name}.{}.png", std::process::id()));
    std::fs::OpenOptions::new().write(true).create_new(true).open(&tmp)?;
    let result = (|| {
        let out = tmp.display().to_string();
        let reply = control::request(run, "screenshot", json!({
            "out": out, "settle_ms": settle_ms, "semantic_pending": true
        }))?;
        if reply["path"] != out || reply["source"] != "vnc"
            || reply["width"] != screen.0 || reply["height"] != screen.1
        {
            return Err(BerryError::protocol("screenshot path, source or screen mismatch"));
        }
        let data = crate::bounded_file::read(&tmp, 64 * 1024 * 1024, "VNC frame")?;
        let digest = crate::png::capture_digest(&data, screen)
            .ok_or_else(|| BerryError::protocol("invalid or missing VNC frame"))?;
        let published = run.join(format!("{name}.png"));
        std::fs::rename(&tmp, &published)?;
        let decoded_sha256: String = digest.iter().map(|b| format!("{b:02x}")).collect();
        control::append_event(run, json!({
            "v":1, "t":"screenshot", "path":published, "source":"vnc",
            "width":screen.0, "height":screen.1, "decoded_sha256":decoded_sha256,
        }));
        Ok(digest)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(tmp);
    }
    result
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
    validate_marker(marker)?;
    let run: PathBuf = find_run(id)?;
    let (records, _) = semantic_snapshot::load(input, Some(expect))?;
    let screen = configured_screen(&run)?;
    let (x, y) = plan(&records, node_id, screen)?;

    // ① 前置证据：串口字节偏移（**点击前**取——取证面以动作为界，不是以
    // 断言时刻为界：点击后的新行才算客机确认，之前的历史一律旧证据）+ 点击前像素。
    let serial = run.join("serial.log");
    let before = capture(&run, "forensics-pre", screen, settle_ms)?;
    let offset = std::fs::metadata(&serial)?.len();

    // ② 发送面：control tap（成功仅证写出——不是执行）。
    control::request(&run, "tap", json!({"x": x, "y": y}))?;

    // ③ 客机状态面：新鲜串口标记（以点击前偏移为界）。
    let fresh = wait_fresh_marker(&serial, marker, timeout_ms, offset);

    // ④ 新帧面 + 像素面：点击后截图（控制端取帧），与前置像素比对。
    let pixel_changed = capture(&run, "forensics-post", screen, settle_ms).ok().map(|after| after != before);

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

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    struct Temp(PathBuf);
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
        }
    }

    fn log(bytes: &[u8]) -> Temp {
        let path = std::env::temp_dir().join(format!(
            "berry-marker-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::write(&path, bytes).unwrap();
        Temp(path)
    }

    #[test]
    fn marker_requires_a_fresh_complete_line() {
        let partial = log(b"boot\nCLICK node=2");
        assert_eq!(
            wait_fresh_marker(&partial.0, "CLICK node=2", 0, 5),
            FreshMarker::Missing
        );

        let stale = log(b"boot\nCLICK node=2\n");
        assert_eq!(
            wait_fresh_marker(&stale.0, "CLICK node=2", 18, 18),
            FreshMarker::Replay
        );

        let split = log(b"boot\nCLICK\nnode=2\n");
        assert_eq!(
            wait_fresh_marker(&split.0, "CLICK\nnode=2", 0, 5),
            FreshMarker::Missing
        );
    }

    #[test]
    fn empty_marker_never_becomes_execution_evidence() {
        let file = log(b"boot\nnew event\n");
        assert_eq!(
            wait_fresh_marker(&file.0, "", 0, 5),
            FreshMarker::Missing
        );
        assert!(validate_marker("").is_err());
        assert!(validate_marker("line\nnext").is_err());
        assert!(validate_marker("CLICK node=2").is_ok());
    }
}
