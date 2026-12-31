//! 轮 12 续片：在线全树语义闭环（`berry semloop`）。
//!
//! 首片（PR #206）落了「读树」：launcher 在 smoke 门内打 `launcher: SEMTREE
//! <i> <hex104>` 全树回执 + `SEMTREE end n=<entries> p=<帧号>` 帧界。本片把
//! 「选节点→执行→验证」接成单命令闭环：
//!
//! 1. **在线树解析**：从靴日志（`--tree-from`）按帧界解析 SEMTREE 回执为
//!    P0 记录集（序号连续、n 与行数一致、node 唯一、几何屏内、标签形态好——
//!    与 gui8 `verify_semantic_tree` 同判据的宿主 Rust 面）；
//! 2. **选节点（在线树为准）**：期望的 `node_id` 须在在线树中在场，且离线
//!    期望锚（--input/--expect 经 semantic_snapshot::load）与在线记录在
//!    几何/角色/动作/状态/标签五面逐位一致——**任何漂移即拒发**（离线锚
//!    只作对拍，不直接当点击依据：防拿过期模型点错位置）；
//! 3. **执行**：节点中心经 control `tap` 发送（坐标层 RFB——回执如实记
//!    `dispatch: "coordinate-rfb"`，非客机 node_id 语义派发）；
//! 4. **验证**：复用轮 05 三面取证（新鲜串口标记 / 控制端取帧 / 前后像素
//!    差），分型红沿用 sent-only / replay / missing-frame / pixel-unchanged。
//!
//! 诚实分界：执行仍是坐标层（发送≠执行由三面取证兜底）；动作面扩列是
//! 纯函数（`available_actions` / `authorize_action`——测试身份只放行
//! Activate，AI工程面 :145-149「测试入口不构成生产授权」）。

use crate::commands::find_run;
use crate::control;
use crate::error::{BerryError, Result};
use crate::semantic_snapshot;
use crate::semantic_tap::{configured_screen, plan};
use serde_json::json;
use std::path::{Path, PathBuf};

use berry_ui::sem::{
    A11yRegion, A11Y_ACTION_ACTIVATE, A11Y_ACTION_ADJUST, A11Y_ACTION_FOCUS,
    A11Y_ACTION_TEXT_EDIT, A11Y_REGION_LEN,
};

// —— 在线树解析（gui8 verify_semantic_tree 的宿主 Rust 面）——

const MARK: &str = "launcher: SEMTREE";

pub(crate) fn hex_to_record(payload: &str, index: usize) -> Result<[u8; A11Y_REGION_LEN]> {
    let mut record = [0u8; A11Y_REGION_LEN];
    if payload.len() != 2 * A11Y_REGION_LEN {
        return Err(BerryError::protocol(format!(
            "semloop: 条目 {index} hex 长度 {} != {}",
            payload.len(),
            2 * A11Y_REGION_LEN
        )));
    }
    const ALPHABET: &[u8; 16] = b"0123456789abcdef";
    for (pair, out) in payload.as_bytes().chunks_exact(2).zip(record.iter_mut()) {
        let hi = ALPHABET
            .iter()
            .position(|&c| c == pair[0])
            .ok_or_else(|| BerryError::protocol(format!("semloop: 条目 {index} hex 坏字符")))?;
        let lo = ALPHABET
            .iter()
            .position(|&c| c == pair[1])
            .ok_or_else(|| BerryError::protocol(format!("semloop: 条目 {index} hex 坏字符")))?;
        *out = (hi << 4 | lo) as u8;
    }
    Ok(record)
}

/// 解析最近一组 SEMTREE 回执（end 帧界后的残行/下一组整组都拒收——只收
/// `end` 前的连续条目行，序号 0 起连续、恰一 end）。
pub fn parse_online_tree(log: &Path, screen: (u32, u32)) -> Result<Vec<A11yRegion>> {
    let text = std::fs::read_to_string(log)
        .map_err(|e| BerryError::device(format!("semloop: read tree log {log:?}: {e}")))?;
    let lines: Vec<&str> = text.lines().collect();
    // 找最后一个完整组：自尾向前找 `end` 行，再回扫条目行。
    let end_at = lines
        .iter()
        .rposition(|l| l.starts_with(MARK) && l.contains(" end n="))
        .ok_or_else(|| BerryError::protocol("semloop: 无 SEMTREE end 帧界行"))?;
    let end = lines[end_at];
    let n: usize = end
        .rsplit("n=")
        .next()
        .and_then(|s| s.split_whitespace().next())
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| BerryError::protocol("semloop: end 行 n 非十进制"))?;
    // 回扫：end 前紧邻的 n 条条目行（序号 n-1..0）。
    let mut records = Vec::with_capacity(n);
    let mut cursor = end_at;
    for expected in (0..n).rev() {
        cursor = cursor.checked_sub(1).ok_or_else(|| {
            BerryError::protocol(format!("semloop: 条目 {expected} 缺行（日志头前越界）"))
        })?;
        let line = lines[cursor];
        let rest = line
            .strip_prefix(&format!("{MARK} {expected} "))
            .ok_or_else(|| {
                BerryError::protocol(format!(
                    "semloop: 条目 {expected} 行形态坏（序号/前缀不符）: {line:?}"
                ))
            })?;
        let record = hex_to_record(rest.trim_end_matches('\r'), expected)?;
        let region = berry_ui::sem::parse_a11y_region(&record).ok_or_else(|| {
            BerryError::protocol(format!("semloop: 条目 {expected} P0 记录解析失败"))
        })?;
        records.push(region);
    }
    records.reverse();
    // end 之后不得有条目行（晚到/串帧即红——对齐 gui8「就绪后零 SEMTREE」纪律）。
    if lines[end_at + 1..].iter().any(|l| l.starts_with(MARK)) {
        return Err(BerryError::protocol(
            "semloop: end 帧界之后仍有 SEMTREE 行（晚到/串帧）",
        ));
    }
    // 独立核对（与 gui8 同判据）：node 唯一非零、几何屏内、标签形态。
    let mut nodes = std::collections::HashSet::new();
    for (i, r) in records.iter().enumerate() {
        if r.node_id == 0 || r.node_id == r.parent_id {
            return Err(BerryError::protocol(format!("semloop: 条目 {i} 节点锚非法")));
        }
        if !nodes.insert(r.node_id) {
            return Err(BerryError::protocol(format!("semloop: node {} 重复", r.node_id)));
        }
        let (right, bottom) = (
            u32::from(r.x) + u32::from(r.w),
            u32::from(r.y) + u32::from(r.h),
        );
        if r.w == 0 || r.h == 0 || right > screen.0 || bottom > screen.1 {
            return Err(BerryError::protocol(format!(
                "semloop: 条目 {i} 几何坏/出屏 ({},{},{}x{}) 屏 {:?}",
                r.x, r.y, r.w, r.h, screen
            )));
        }
        if usize::from(r.label_len) > r.label.len() {
            return Err(BerryError::protocol(format!("semloop: 条目 {i} 标签长度坏")));
        }
        if std::str::from_utf8(&r.label[..usize::from(r.label_len)]).is_err() {
            return Err(BerryError::protocol(format!("semloop: 条目 {i} 标签非 UTF-8")));
        }
    }
    if records.is_empty() {
        return Err(BerryError::protocol("semloop: 在线树为空"));
    }
    Ok(records)
}

/// 在线树中定位期望节点并五面对拍（几何/角色/动作/状态/标签）。
fn anchor_online<'a>(
    online: &'a [A11yRegion],
    offline: &[A11yRegion],
    node_id: u32,
) -> Result<&'a A11yRegion> {
    let hit = online
        .iter()
        .find(|r| r.node_id == node_id)
        .ok_or_else(|| {
            BerryError::protocol(format!(
                "semloop: 期望节点 {node_id} 不在在线树中（树漂移——拒发）"
            ))
        })?;
    let pin = offline
        .iter()
        .find(|r| r.node_id == node_id)
        .ok_or_else(|| {
            BerryError::protocol(format!("semloop: 期望节点 {node_id} 不在离线锚中"))
        })?;
    let faces: [(u32, u32, &str); 7] = [
        (u32::from(hit.x), u32::from(pin.x), "x"),
        (u32::from(hit.y), u32::from(pin.y), "y"),
        (u32::from(hit.w), u32::from(pin.w), "w"),
        (u32::from(hit.h), u32::from(pin.h), "h"),
        (u32::from(hit.role), u32::from(pin.role), "role"),
        (u32::from(hit.actions), u32::from(pin.actions), "actions"),
        (u32::from(hit.state), u32::from(pin.state), "state"),
    ];
    for (a, b, name) in faces {
        if a != b {
            return Err(BerryError::protocol(format!(
                "semloop: 节点 {node_id} {name} 面漂移（在线 {a} != 锚 {b}）——拒发"
            )));
        }
    }
    if hit.label_len != pin.label_len
        || hit.label[..usize::from(hit.label_len)] != pin.label[..usize::from(pin.label_len)]
    {
        return Err(BerryError::protocol(format!(
            "semloop: 节点 {node_id} 标签面漂移——拒发"
        )));
    }
    Ok(hit)
}

// —— 动作面扩列（纯函数首片；AI工程面 :145-149「测试入口不构成生产授权」）——

/// P0 记录的可用动作列表（位判定）。
pub fn available_actions(region: &A11yRegion) -> Vec<&'static str> {
    let mut out = Vec::new();
    if region.actions & A11Y_ACTION_FOCUS != 0 {
        out.push("focus");
    }
    if region.actions & A11Y_ACTION_ACTIVATE != 0 {
        out.push("activate");
    }
    if region.actions & A11Y_ACTION_ADJUST != 0 {
        out.push("adjust");
    }
    if region.actions & A11Y_ACTION_TEXT_EDIT != 0 {
        out.push("text-edit");
    }
    out
}

/// 动作授权：测试身份只放行 Activate（生产须验签+验能力——本片不实现）。
pub fn authorize_action(
    region: &A11yRegion,
    action: &str,
    test_identity: bool,
) -> Result<()> {
    let list = available_actions(region);
    if !list.contains(&action) {
        return Err(BerryError::protocol(format!(
            "semloop: 节点 {} 无动作 {action}（可用 {:?}）",
            region.node_id, list
        )));
    }
    if test_identity && action != "activate" {
        return Err(BerryError::new(
            6,
            format!(
                "semloop: 测试身份只放行 activate，{action} 须生产验签+验能力（AI工程面 :145-149）"
            ),
        ));
    }
    Ok(())
}

/// `berry semloop` 执行体：读树→选节点→执行→验证。
#[allow(clippy::too_many_arguments)]
pub fn run(
    id: Option<&str>,
    tree_from: &Path,
    input: &Path,
    expect: &Path,
    node_id: u32,
    marker: &str,
    timeout_ms: u64,
    settle_ms: u64,
    json_mode: bool,
) -> Result<()> {
    crate::semantic_forensics::validate_marker(marker)?;
    let run: PathBuf = find_run(id)?;
    let screen = configured_screen(&run)?;
    // ① 读树（在线树为准）。
    let online = parse_online_tree(tree_from, screen)?;
    // ② 选节点：离线锚对拍（任何漂移拒发）。
    let (offline, _) = semantic_snapshot::load(input, Some(expect))?;
    let hit = anchor_online(&online, &offline, node_id)?;
    // 动作面：本命令只发 activate（测试身份面——其余动作位纯函数可判可拒）。
    authorize_action(hit, "activate", true)?;
    // 节点中心（与 semantic_tap::plan 同几何规则，但取自在线树记录）。
    let records = [hit.clone()];
    let (x, y) = plan(&records, node_id, screen)?;

    // ③ 执行前置：串口偏移（点击前取）+ 前帧像素。
    let serial = run.join("serial.log");
    let offset = std::fs::metadata(&serial).map(|m| m.len()).unwrap_or(0);
    let pre_png = run.join("semloop-pre.png");
    control::request(
        &run,
        "screenshot",
        json!({"out": pre_png.display().to_string(), "settle_ms": settle_ms}),
    )?;
    let pre_bytes = std::fs::read(&pre_png)
        .map_err(|e| BerryError::device(format!("semloop: read pre png: {e}")))?;
    // ④ 执行（坐标层 RFB 经 control tap——如实记 dispatch 面）。
    control::request(&run, "tap", json!({"x": x, "y": y}))?;
    // ⑤ 验证：三面（轮 05 wait_fresh_marker 偏移语义）。
    let fresh = crate::semantic_forensics::wait_fresh_marker(&serial, marker, timeout_ms, offset);
    let post_png = run.join("semloop-post.png");
    let frame = control::request(
        &run,
        "screenshot",
        json!({"out": post_png.display().to_string(), "settle_ms": settle_ms}),
    )
    .ok()
    .and_then(|_| std::fs::read(&post_png).ok());
    let pixel_changed = frame.as_ref().map(|b| b != &pre_bytes[..]);

    let (verdict, classification, code) = match (fresh, pixel_changed) {
        (
            crate::semantic_forensics::FreshMarker::Fresh,
            Some(true),
        ) => ("confirmed", "confirmed", 0),
        (crate::semantic_forensics::FreshMarker::Fresh, None) => {
            ("red", "missing-frame", 8)
        }
        (crate::semantic_forensics::FreshMarker::Fresh, Some(false)) => {
            ("red", "pixel-unchanged", 8)
        }
        (crate::semantic_forensics::FreshMarker::Replay, _) => ("red", "replay", 8),
        (crate::semantic_forensics::FreshMarker::Missing, _) => ("red", "sent-only", 8),
    };
    let receipt = json!({
        "v": 1, "t": "semloop", "schema": "berry.semloop.v2",
        "run": run, "tree_from": tree_from, "tree_entries": online.len(),
        "node_id": node_id, "x": x, "y": y, "marker": marker,
        "dispatch": "coordinate-rfb",
        "actions": available_actions(hit),
        "sent": true, "marker_fresh": fresh == crate::semantic_forensics::FreshMarker::Fresh,
        "marker_replay": fresh == crate::semantic_forensics::FreshMarker::Replay,
        "frame": pixel_changed.is_some(), "pixel_changed": pixel_changed,
        "verdict": verdict, "classification": classification,
    });
    if json_mode {
        println!("{receipt}");
    } else {
        println!(
            "semloop {verdict} ({classification}): run={} tree={} node={node_id} x={x} y={y}",
            run.display(),
            online.len()
        );
    }
    if code != 0 {
        return Err(BerryError::new(
            code,
            format!("semloop: {classification}（三面证据未齐——不发送当执行）"),
        )
        .with_hint(match classification {
            "replay" => "标记在点击前已存在且无新行：旧证据重放",
            "sent-only" => "指针事件已写出但客机无新串口标记：仅发送成功",
            "missing-frame" => "点击后控制端取不到新帧：缺帧",
            _ => "像素面无变化：旧帧或点击无视觉效果",
        }));
    }
    Ok(())
}
