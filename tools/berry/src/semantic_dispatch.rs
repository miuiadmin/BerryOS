//! 轮 12 三片：客机 node_id 语义派发宿主命令（`berry semdispatch`）。
//!
//! 「执行」从坐标层 RFB 升级为客机按节点身份派发：宿主经**正常输入链**
//! （control `text` op → RFB 键事件 → virtio 键盘 → 启动器 `on_key` 收敛点）
//! 注入哨兵键序列 `SEMDISPATCH <node_id>\n`；客机在 smoke 门内重组哨兵，
//! 在**当前活树**校验该节点的 Activate/可见/未禁用/几何命中，再走与真实
//! 点击同一的命中路径派发，并打 `launcher: SEMDISPATCH <node_id> ok` 或
//! 分型拒绝行。宿主随后收三面取证（新鲜串口标记 + 控制端取帧 + 前后像素
//! 差——轮 05 纪律）：客机拒绝行本身即红（分型透传），其余分型红沿用
//! sent-only / replay / missing-frame / pixel-unchanged。
//!
//! 防旁路铁律（AI工程面 :145-149「测试入口不构成生产授权」）：客机侧哨兵
//! 只在 smoke 门（GUI8.SMK 数据盘哨兵）内可达，常态零重组零输出；本命令
//! 不新增任何绕过输入链的通道。

use crate::commands::find_run;
use crate::control;
use crate::error::{BerryError, Result};
use crate::semantic_forensics::{wait_fresh_marker_filtered, FreshMarker};
use serde_json::json;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// 等待新鲜 `SEMDISPATCH` 回执行并区分客机分型。
///
/// 返回 (ok, classification)：ok=true 表示 `ok` 行新鲜到达；false 时
/// classification 给红分型（客机拒绝面透传 / sent-only / replay）。
fn parse_dispatch_line<'a>(line: &'a [u8], prefix: &[u8]) -> Option<(u32, &'a [u8])> {
    if line.last() != Some(&b'\n') || !line.starts_with(prefix) {
        return None;
    }
    let body = &line[prefix.len()..line.len() - 1];
    let body = body.strip_suffix(&[b'\r']).unwrap_or(body);
    let mut fields = body.split(|&b| b == b' ');
    let node = fields.next()?;
    let verdict = fields.next()?;
    // Exactly `<decimal-node> <single-verdict>`; trailing fields, tabs and
    // repeated spaces are malformed rather than a successful receipt.
    if fields.next().is_some()
        || node.is_empty()
        || !node.iter().all(|byte| byte.is_ascii_digit())
        || verdict.is_empty()
        || verdict.iter().any(|byte| byte.is_ascii_whitespace())
    {
        return None;
    }
    Some((std::str::from_utf8(node).ok()?.parse().ok()?, verdict))
}

fn wait_dispatch_receipt(
    serial: &Path,
    timeout_ms: u64,
    offset: u64,
    expected_node: u32,
) -> (bool, &'static str) {
    let deadline = Instant::now() + Duration::from_millis(timeout_ms.max(50));
    let offset = offset as usize;
    let mut stale_classification = None;
    let mut wrong_node = false;
    let mut duplicate_receipt = false;
    let prefix = b"launcher: SEMDISPATCH ";
    loop {
        if let Ok(data) = std::fs::read(serial) {
            let tail = &data[offset.min(data.len()) as usize..];
            // Only complete records count, and the receipt node must match
            // this request; another concurrent action cannot confirm it.
            let mut expected_verdict = None;
            for line in tail.split_inclusive(|&b| b == b'\n') {
                if !line.starts_with(prefix) {
                    continue;
                }
                let Some((node, verdict)) = parse_dispatch_line(line, prefix) else {
                    stale_classification = Some("guest-unknown-verdict");
                    continue;
                };
                if node != expected_node {
                    wrong_node = true;
                    continue;
                }
                if expected_verdict.replace(verdict).is_some() {
                    duplicate_receipt = true;
                }
            }
            if duplicate_receipt {
                stale_classification = Some("guest-duplicate-receipt");
            } else if let Some(verdict) = expected_verdict {
                match verdict {
                    b"ok" => return (true, "confirmed"),
                    b"node-absent" | b"not-activate" | b"not-visible" | b"disabled"
                    | b"geometry-mismatch" => {
                        let name = match verdict {
                            b"node-absent" => "guest-node-absent",
                            b"not-activate" => "guest-not-activate",
                            b"not-visible" => "guest-not-visible",
                            b"disabled" => "guest-disabled",
                            _ => "guest-geometry-mismatch",
                        };
                        return (false, name);
                    }
                    _ => stale_classification = Some("guest-unknown-verdict"),
                }
            }
            if wrong_node && stale_classification.is_none() {
                stale_classification = Some("guest-node-mismatch");
            }
            // A complete matching receipt before the action boundary is old
            // evidence; partial lines are deliberately not receipts.
            if stale_classification.is_none()
                && data[..offset.min(data.len())]
                    .split_inclusive(|&b| b == b'\n')
                    .any(|line| {
                        if line.last() != Some(&b'\n') || !line.starts_with(prefix) {
                            return false;
                        }
                        parse_dispatch_line(line, prefix).is_some_and(|(node, _)| node == expected_node)
                    })
            {
                stale_classification = Some("replay");
            }
        }
        if Instant::now() >= deadline {
            return (
                false,
                stale_classification.unwrap_or("sent-only"),
            );
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// `berry semdispatch` 执行体（回执 schema = berry.semdispatch.v1）。
#[allow(clippy::too_many_arguments)]
pub fn run(
    id: Option<&str>,
    node_id: u32,
    marker: &str,
    timeout_ms: u64,
    settle_ms: u64,
    json_mode: bool,
) -> Result<()> {
    crate::semantic_forensics::validate_marker(marker)?;
    let run: PathBuf = find_run(id)?;

    // ① 执行前置：串口偏移（派发前取——以动作为界）+ 前帧像素。
    let serial = run.join("serial.log");
    let offset = std::fs::metadata(&serial).map(|m| m.len()).unwrap_or(0);
    let pre_png = run.join("semdispatch-pre.png");
    control::request(
        &run,
        "screenshot",
        json!({"out": pre_png.display().to_string(), "settle_ms": settle_ms}),
    )?;
    let pre_bytes = std::fs::read(&pre_png)
        .map_err(|e| BerryError::device(format!("semdispatch: read pre png: {e}")))?;

    // ② 执行：经正常输入链注入哨兵（control text op = RFB 键事件路径）。
    let request = format!("SEMDISPATCH {node_id}\n");
    control::request(&run, "text", json!({"text": request}))?;

    // ③ 客机回执行（新鲜 = 偏移后新行；客机拒绝行即红且分型透传）。
    let (receipt_ok, guest_classification) =
        wait_dispatch_receipt(&serial, timeout_ms, offset, node_id);

    // ④ 新帧面 + 像素面（客机已拒时跳过——分型以客机为准）。
    let (frame, pixel_changed) = if receipt_ok {
        let post_png = run.join("semdispatch-post.png");
        let frame = control::request(
            &run,
            "screenshot",
            json!({"out": post_png.display().to_string(), "settle_ms": settle_ms}),
        )
        .ok()
        .and_then(|_| std::fs::read(&post_png).ok());
        let pixel = frame.as_ref().map(|b| b != &pre_bytes[..]);
        (pixel.is_some(), pixel)
    } else {
        (false, None)
    };

    // ⑤ 兜底：客机 ok 但 marker 面缺席（marker 是宿主侧自定义确认标记，
    //    与 SEMDISPATCH 回执独立——都须新鲜）。
    let marker_fresh = if receipt_ok {
        wait_fresh_marker_filtered(
            &serial,
            marker,
            timeout_ms.max(200),
            offset,
            |line| !line.starts_with(b"launcher: SEMDISPATCH "),
        )
            == FreshMarker::Fresh
    } else {
        false
    };

    let (verdict, classification, code) = if !receipt_ok {
        ("red", guest_classification, 8)
    } else {
        match (marker_fresh, frame, pixel_changed) {
            (true, true, Some(true)) => ("confirmed", "confirmed", 0),
            (true, false, Some(true)) => ("confirmed", "confirmed", 0),
            (true, _, None) => ("red", "missing-frame", 8),
            (true, _, Some(false)) => ("red", "pixel-unchanged", 8),
            (false, _, _) => ("red", "replay", 8),
        }
    };
    let receipt = json!({
        "v": 1, "t": "semdispatch", "schema": "berry.semdispatch.v1",
        "run": run, "node_id": node_id, "marker": marker,
        "dispatch": "guest-node-id", "channel": "input-chain-text-sentinel",
        "sent": true, "receipt_ok": receipt_ok,
        "marker_fresh": marker_fresh, "frame": frame, "pixel_changed": pixel_changed,
        "verdict": verdict, "classification": classification,
    });
    if json_mode {
        println!("{receipt}");
    } else {
        println!(
            "semdispatch {verdict} ({classification}): run={} node={node_id}",
            run.display()
        );
    }
    if code != 0 {
        let hint = match classification {
            c if c.starts_with("guest-") => "客机按当前活树拒绝派发（分型见 classification）——不发送当执行",
            "replay" => "标记在派发前已存在且无新行：旧证据重放",
            "sent-only" => "哨兵已注入但客机无新回执行：仅发送成功",
            "missing-frame" => "派发后控制端取不到新帧：缺帧",
            _ => "像素面无变化：旧帧或派发无视觉效果",
        };
        return Err(
            BerryError::new(code, format!("semdispatch: {classification}"))
                .with_hint(hint),
        );
    }
    Ok(())
}
