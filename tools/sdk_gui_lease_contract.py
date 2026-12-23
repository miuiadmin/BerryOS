#!/usr/bin/env python3
"""核对 SharedPixels 单帧线程的源码顺序与租约模型；不执行 Rust 或并发读写。"""
from __future__ import annotations

import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
OWNER = "single-frame-thread"
FILES = {
    "doc": "user/berry-sdk/README.md",
    "sdk": "user/berry-sdk/src/gui.rs",
    "icons": "user/berry-ui/src/metrics.rs",
    "paint": "user/berry-ui/src/paint.rs",
    "cmd": "user/berry-gfx/src/cmd.rs",
    "queue": "user/berry-gfx/src/queue.rs",
    "camera": "user/bins/camera/src/main.rs",
}


class Violation(Exception):
    """首个失败的具名断言；自检逐项核对，其他错误不得代偿。"""


def require(condition: bool, name: str) -> None:
    if not condition:
        raise Violation(name)


# 只检查下面明确列出的 Rust 词元和块，不展开宏、不推断跨函数控制流。
# 字面量留一个占位词元，避免把两侧拼成锚点；'a / 'static 不是字符常量。
TOKEN = re.compile(
    r'//[^\n]*|/\*|(?P<literal>[bc]?r(?P<hash>#*)".*?"(?P=hash)|[bc]?"(?:\\.|[^"\\])*"'
    r"|b?'(?:\\(?:x[\da-fA-F]{2}|u\{[\da-fA-F_]+\}|.)|[^'\\\n])')|\w+|\S", re.S
)
BLOCK = re.compile(r"/\*|\*/")


def rust(text: str) -> str:
    tokens = []
    pos = 0
    while match := TOKEN.search(text, pos):
        pos = match.end()
        word = match[0]
        if word.startswith("//"):
            continue
        if word == "/*":
            depth = 1
            for delimiter in BLOCK.finditer(text, pos):
                depth += 1 if delimiter[0] == "/*" else -1
                if depth == 0:
                    pos = delimiter.end()
                    break
            require(depth == 0, "rust.comment")
            continue
        tokens.append("@" if match["literal"] else word)
    return " ".join(tokens)


def sites(code: str, anchor: str) -> list[int]:
    pattern = r"(?<!\S)" + re.escape(rust(anchor)) + r"(?!\S)"
    return [m.start() for m in re.finditer(pattern, code)]


def one(code: str, name: str, anchor: str) -> int:
    found = sites(code, anchor)
    require(len(found) == 1, name)
    return found[0]


def body(code: str, name: str, head: str) -> str:
    start = one(code, name, head)
    opening = code.find("{", start + len(rust(head)) - 1)
    require(opening >= 0 and ";" not in code[start:opening], name)
    depth = 0
    for i in range(opening, len(code)):
        if code[i] == "{":
            depth += 1
        elif code[i] == "}":
            depth -= 1
            if depth == 0:
                return code[opening + 1:i].strip()
    raise Violation(name)


def ordered(code: str, group: str, anchors: dict[str, str]) -> dict[str, int]:
    positions = {key: one(code, f"{group}.{key}", text) for key, text in anchors.items()}
    require(list(positions.values()) == sorted(positions.values()), group + ".order")
    return positions


def check_doc(text: str) -> None:
    sections = re.findall(r"^## SharedPixels 帧租约\s*$(.*?)(?=^## |\Z)", text, re.M | re.S)
    require(len(sections) == 1, "doc.section")
    doc = sections[0].replace("`", "")
    require("owner 刻意不实现跨线程共享" in doc, "doc.owner")
    require("regen(&mut self" in doc and "render_text_frame_with_icons" in doc, "doc.lease")
    require("runtime_race=NOT_MEASURED" in doc and "guest_confirmed=false" in doc, "doc.bound")


SDK_SIGNATURES = {
    "new": "pub fn new(slab: &'static mut [u32]) -> Self {",
    "len": "pub fn len(&self) -> usize {",
    "get": "pub fn get(&self) -> &[u32] {",
    "regen": "pub fn regen(&mut self, f: impl FnOnce(&mut [u32])) {",
}
PIXELS = "fn pixels(&self, id: u16) -> Option<&[u32]>"
ARGB = ("Argb", "ScaledArgb", "SmoothArgb", "PremulArgb", "PremulScaledArgb")


def check_sdk(code: str) -> None:
    one(code, "sdk.type", "pub struct SharedPixels {")
    require(rust("slab: &'static mut [u32]") in code, "sdk.owner")
    require(rust("PhantomData<*mut ()>") in code, "sdk.thread_local")
    require("unsafe impl Send" not in code and "unsafe impl Sync" not in code, "sdk.unsafe_threading")
    require("AtomicPtr" not in code, "sdk.atomic_ptr")
    impl = body(code, "sdk.impl", "impl SharedPixels {")
    for key, signature in SDK_SIGNATURES.items():
        one(impl, "sdk." + key, signature)


def check_icons(code: str) -> None:
    # 直接核对 trait 声明而非 SDK 的 SAFETY 注释，避免虚构超 trait。
    trait = body(code, "icons.trait", "pub trait IconSource {")
    one(trait, "icons.pixels", PIXELS + ";")


def check_paint(code: str) -> None:
    emit = body(code, "paint.emit", "fn emit_image<'a>(")
    ordered(emit, "paint", {
        "pixels": "let px = icons.pixels(id);", "some": "if let Some(px) = px {",
        "source": "let src = if", "record": "enc.draw_image(src, x, y, fg, None)",
    })
    for variant in ARGB:
        fields = body(emit, "paint." + variant, f"ImageSrc::{variant} {{")
        require(fields.endswith(" px"), "paint.px." + variant)


def check_cmd(code: str) -> None:
    images = body(code, "cmd.image", "pub enum ImageSrc<'a> {")
    for variant in ARGB:
        fields = body(images, "cmd." + variant, variant + " {")
        one(fields, "cmd.px." + variant, "px: &'a [u32]")
    cmd = body(code, "cmd.type", "pub enum Cmd<'a> {")
    one(cmd, "cmd.draw", "DrawImage { src: ImageSrc<'a>,")
    one(code, "cmd.list", "pub struct DisplayList<'a> { cmds: [Option<Cmd<'a>>; MAX_CMDS],")
    listing = body(code, "cmd.list_impl", "impl<'a> DisplayList<'a> {")
    push = body(listing, "cmd.push", "pub fn push(&mut self, cmd: Cmd<'a>)")
    one(push, "cmd.store", "self.cmds[self.len] = Some(cmd);")
    one(code, "cmd.encoder", "pub struct CommandEncoder<'a> { list: DisplayList<'a>,")
    enc = body(code, "cmd.impl", "impl<'a> CommandEncoder<'a> {")
    one(enc, "cmd.record", "pub fn record(&mut self, cmd: Cmd<'a>) -> Result<(), CmdError> { self.list.push(cmd) }")
    draw = body(enc, "cmd.draw_image", "pub fn draw_image(&mut self, src: ImageSrc<'a>,")
    one(draw, "cmd.enqueue", "self.record(Cmd::DrawImage { src, x, y, fg, bg })")
    one(enc, "cmd.finish", "pub fn finish(self) -> DisplayList<'a> { self.list }")


def check_queue(code: str) -> None:
    queue = body(code, "queue.impl", "impl Queue {")
    submit = body(queue, "queue.signature", "pub fn submit<'a>(&mut self, dl: &DisplayList<'a>, "
                  "target: &mut [u8], desc: &TextureDesc, pass: &PassDescriptor,) -> Result<(), SubmitError> {")
    require(submit.endswith(rust("self.submit_inner(dl, target, desc, clear, pass.dirty)")), "queue.sync")
    inner = body(queue, "queue.inner", "fn submit_inner<'a>(&mut self, dl: &DisplayList<'a>,")
    require(not sites(queue, "async fn submit_inner"), "queue.sync")
    preflight = "for (i, cmd) in dl.iter().enumerate() {"
    ordered(inner, "queue", {
        "buffer": "desc.check_buf(target.len())", "preflight": preflight, "replay": "for cmd in dl.iter() {",
    })
    checks = body(inner, "queue.preflight", preflight)
    argb = body(checks, "queue.pixels", "Cmd::DrawImage { src: ImageSrc::Argb { w, h, px }, .. } => {")
    one(argb, "queue.pixel_count", "px.len() as u64")
    replay = body(inner, "queue.replay", "for cmd in dl.iter() {")
    one(replay, "queue.raster", "_ => raster::exec(target, desc, cmd, &cur_clip, cur_alpha),")
    require(inner.endswith(rust("Ok(())")), "queue.done")


# 所有关键调用必须在同一个 run 循环；送帧链还须在同一个 out.drew 词法块顶层。
FRAME = {
    "finish": "let dl = enc.finish();",
    "queue": "Queue::new().submit(&dl, fb, &desc, &pass)",
    "submit": "let token = match gui.submit(",
    "callback": "gui.frame_callback(token)",
    "release": "gui.release()",
}
LOOP = {
    "encoder": "let mut enc = CommandEncoder::new();",
    "render": "let out = ui.render_text_frame_with_icons(",
    "drew": "if out.drew {",
}
WRITERS = {"tick": "if t_now >= app.next_motion {", "flash": "EV_FLASH => {", "flip": "EV_FLIP => {"}
REGEN = "scene_regen(app.front, app.flash_auto, app.tick, &mut app.scene);"


def direct(code: str, key: str, pos: int) -> None:
    require(code.count("{", 0, pos) == code.count("}", 0, pos), "camera.scope." + key)


def check_camera(code: str) -> int:
    icons = body(code, "camera.icons", "impl metrics::IconSource for CamSource<'_> {")
    pixels = body(icons, "camera.pixels", PIXELS + " {")
    one(pixels, "camera.get", "SCENE_ID => Some(self.scene.get())")
    writer = body(code, "camera.writer", "fn scene_regen(")
    one(writer, "camera.regen", "scene.regen(|out| gen_scene(front, flash_auto, tick, out));")
    run = body(code, "camera.run", "fn run(")
    loop = body(run, "camera.loop", "loop {")
    positions = ordered(loop, "camera", {**LOOP, **FRAME})
    for key in LOOP:
        direct(loop, key, positions[key])
    # 赋值锚点以外的重复调用也要拒绝，避免早于写入的另一处录制被漏检。
    for call in ("ui.render_text_frame_with_icons(", "enc.finish(", "Queue::new().submit(", "gui.submit(",
                 "gui.frame_callback(", "gui.release("):
        one(loop, "camera.unique." + call, call)
    require(not sites(loop, ".regen("), "camera.direct_write")
    regens = sites(loop, "scene_regen(")
    require(all(i < positions["render"] for i in regens), "camera.late_write")
    for label, branch in WRITERS.items():
        one(body(loop, "camera." + label, branch), "camera." + label, REGEN)
    frame = body(loop, "camera.drew", LOOP["drew"])
    for key, anchor in FRAME.items():
        direct(frame, key, one(frame, "camera.scope." + key, anchor))
    # dl 是绘制分支的局部变量，仅绑定一次、传给软件队列一次；列表不在帧尾外留用。
    require(len(sites(loop, "dl")) == 2, "camera.list_scope")
    return len(regens)


# 独立的正向模型。列表持有读租约，提交返回并非可写点，必须再经过 drop。
TRANSITIONS = {
    "Available": {"regen": "Regen", "get": "DL_READY", "pixels": "DL_READY", "skip": "Available"},
    "Regen": {"regen_done": "Available"},
    "DL_READY": {"get": "DL_READY", "pixels": "DL_READY", "submit_enter": "Submitting"},
    "Submitting": {"submit_done": "Submitted"},
    "Submitted": {"dl_drop": "Available"},
}


def owned(events: str) -> list[tuple[str, str]]:
    return [(OWNER, event) for event in events.split()]


def trace(events: list[tuple[str, str]]) -> None:
    state = "Available"
    for actor, event in events:
        require(actor == OWNER, "trace.owner")
        require(event in TRANSITIONS[state], f"trace.{state}.{event}")
        state = TRANSITIONS[state][event]
    require(state == "Available", "trace.unfinished." + state)


def mode(args: list[str]) -> str:
    require(args in (["--check"], ["--selftest"]), "cli.mode")
    return args[0]


CHECKS = {"sdk": check_sdk, "icons": check_icons, "paint": check_paint,
          "cmd": check_cmd, "queue": check_queue, "camera": check_camera}


def check(src: dict[str, str]) -> dict:
    check_doc(src["doc"])
    counts = {key: validator(rust(src[key])) for key, validator in CHECKS.items()}
    trace(owned("skip regen regen_done skip"))
    trace(owned("regen regen_done pixels get submit_enter submit_done dl_drop regen regen_done"))
    trace(owned("get submit_enter submit_done dl_drop skip"))
    # 旧 Rust 注释仅作偏差报告，不作为契约或 trait 形状的依据。
    stale = []
    if "只在界面库一次 `pixels()` 调用内" in src["sdk"]:
        stale.append("pixels-call-only")
    if "IconSource: Send + Sync" in src["sdk"]:
        stale.append("icon-supertraits")
    return {
        "schema": "berry.sdk-gui-lease.v1", "scope": "source-order+lease-model",
        "owner": OWNER, "lease_end": "submit_done+dl_drop", "camera_regen_sites": counts["camera"],
        "contract": FILES["doc"], "rust_comment_drift": stale,
        "runtime_race": "NOT_MEASURED", "guest_confirmed": False, "async_backend": "NOT_PROVEN",
    }


def selftest(src: dict[str, str]) -> int:
    rejected = 0

    def reject(reason, fn, arg):
        nonlocal rejected
        try:
            fn(arg)
        except Violation as exc:
            if str(exc) != reason:
                raise RuntimeError(f"期望 {reason}，实际 {exc}") from exc
            rejected += 1
        else:
            raise RuntimeError(f"变异漏检：{reason}")

    def mutate(key, old, new, reason):
        require(old in src[key] and old != new, "fixture." + reason)
        changed = src[key].replace(old, new, 1)
        if key == "doc":
            reject(reason, check_doc, changed)
        else:
            reject(reason, CHECKS[key], rust(changed))

    mutate("doc", "owner 刻意不实现跨线程共享", "owner", "doc.owner")
    mutate("doc", "render_text_frame_with_icons", "render_text_frame", "doc.lease")
    mutate("doc", "runtime_race=NOT_MEASURED", "runtime_race=MEASURED", "doc.bound")
    for name, signature in SDK_SIGNATURES.items():
        mutate("sdk", signature, signature.replace("pub fn", "fn"), "sdk." + name)
    mutate("sdk", "pub fn regen(&mut self,", "pub fn regen(&self,", "sdk.regen")
    mutate("icons", "pub trait IconSource {", "pub trait IconSource: Send + Sync {", "icons.trait")
    mutate("icons", PIXELS + ";", "/* " + PIXELS + "; */", "icons.pixels")
    mutate("paint", "let px = icons.pixels(id);", "let px = None;", "paint.pixels")
    mutate("paint", "enc.draw_image(src, x, y, fg, None)", "enc.present(rect)", "paint.record")
    mutate("cmd", "px: &'a [u32]", "px: &'static [u32]", "cmd.px.Argb")
    mutate("cmd", "cmds: [Option<Cmd<'a>>", "cmds: [Option<Cmd<'static>>", "cmd.list")
    mutate("cmd", "list: DisplayList<'a>", "list: DisplayList<'static>", "cmd.encoder")
    mutate("cmd", "self.cmds[self.len] = Some(cmd);", "self.cmds[self.len] = None;", "cmd.store")
    mutate("cmd", "pub fn finish(self)", "pub fn finish(&self)", "cmd.finish")
    mutate("queue", "pub fn submit<'a>", "pub async fn submit<'a>", "queue.signature")
    mutate("queue", "fn submit_inner<'a>", "async fn submit_inner<'a>", "queue.sync")
    mutate("queue", "!= px.len() as u64", "!= 0", "queue.pixel_count")
    mutate("queue", "self.submit_inner(dl, target, desc, clear, pass.dirty)", "Ok(())", "queue.sync")
    mutate("queue", "for (i, cmd) in dl.iter().enumerate()", "for cmd in pending", "queue.preflight")
    mutate("queue", "raster::exec(target, desc, cmd, &cur_clip, cur_alpha)", "()", "queue.raster")

    camera = src["camera"]
    for name, anchor in {**LOOP, **FRAME}.items():
        # 保留原来的块结构，以便确认缺失的是具体锚点。
        mutate("camera", anchor, "missing" + (" {" if anchor.endswith("{") else ""), "camera." + name)
    for label, branch in WRITERS.items():
        before, separator, after = camera.partition(branch)
        require(bool(separator) and REGEN in after, "fixture." + label)
        removed = before + separator + after.replace(REGEN, "", 1)
        reject("camera." + label, check_camera, rust(removed))
        if label == "tick":
            # 三个区间：录制→回放、回放→窗口提交、窗口提交→回调。
            for target in (FRAME["finish"], FRAME["submit"], "let done = match gui.frame_callback(token)"):
                moved = removed.replace(target, REGEN + target, 1)
                reject("camera.late_write", check_camera, rust(moved))
    mutate("camera", "presented += 1;", REGEN + "presented += 1;", "camera.late_write")
    mutate("camera", WRITERS["tick"], "ui.render_text_frame_with_icons();" + WRITERS["tick"], "camera.unique.ui.render_text_frame_with_icons(")
    mutate("camera", "gui.release()", "{gui.release()}", "camera.scope.release")
    mutate("camera", "presented += 1;", "app.scene.regen(|_| {});", "camera.direct_write")
    mutate("camera", "presented += 1;", "keep(&dl);", "camera.list_scope")
    swapped = camera.replace(FRAME["callback"], "__SWAP__").replace(FRAME["release"], FRAME["callback"])
    reject("camera.order", check_camera, rust(swapped.replace("__SWAP__", FRAME["release"])))
    # 注释、字符串内的伪调用不算写点，也不能代替已删除的真实调用。
    fake = '/* 外 /* scene_regen(x); */ */ r#"scene_regen(x); {"#; '
    check_camera(rust(camera.replace(FRAME["finish"], fake + FRAME["finish"])))
    mutate("camera", "gui.release()", 'r#"gui.release()"#', "camera.release")

    for events, reason in (
        ("get regen", "trace.DL_READY.regen"), ("regen regen", "trace.Regen.regen"),
        ("regen get", "trace.Regen.get"), ("regen pixels", "trace.Regen.pixels"),
        ("pixels submit_enter regen", "trace.Submitting.regen"),
        ("get submit_enter submit_done regen", "trace.Submitted.regen"),
        ("pixels dl_drop", "trace.DL_READY.dl_drop"), ("get skip", "trace.DL_READY.skip"),
        ("get submit_enter dl_drop", "trace.Submitting.dl_drop"),
        ("get submit_enter submit_done", "trace.unfinished.Submitted"),
    ):
        reject(reason, trace, owned(events))
    reject("trace.owner", trace, owned("get submit_enter") + [("worker", "submit_done")])
    for args in ([], ["--sync"], ["--check", "--selftest"], ["--check", "--check"]):
        reject("cli.mode", mode, args)
    return rejected


def main(args: list[str]) -> int:
    try:
        command = mode(args)
        src = {key: (ROOT / path).read_text(encoding="utf-8") for key, path in FILES.items()}
        receipt = check(src)
        if command == "--selftest":
            receipt["mutations_rejected"] = selftest(src)
        print(json.dumps(receipt, sort_keys=True))
        return 0
    except (Violation, OSError, RuntimeError) as exc:
        print(f"SDK 帧租约检查失败：{exc}", file=sys.stderr)
        return 2 if str(exc) == "cli.mode" else 1


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
