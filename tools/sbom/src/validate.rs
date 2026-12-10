//! §3.2 结构校验器：只判 releng 总体设计 §3.2 写明的结构。输入是整份 SBOM 的
//! JSON 文本，输出全部违例——空表即合规。坏 JSON 记一条路径为 `$` 的违例；
//! 途中缺了容器（`metadata` 不是对象）就记到缺处为止，不 panic。
//! `metadata.tools` 的形状不判（取值政策待裁，归设计的令牌条）。
//!
//! 「每项」型条款（`hashes` 每项、`components` 每项、`licenses[].license.id`）
//! 只判在场的元素：数组缺席不记，在场而不是数组记在数组自己的路径上。

use crate::json::{self, Value};

/// 结构违例：`path` 是违例处的路径（`$` 是顶层，数组元素带下标），`expect`
/// 是契约的期望，括号里是实得。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Violation {
    /// 违例处的路径，如 `components[0].purl`。
    pub path: String,
    /// 契约的期望与实得。
    pub expect: String,
}

/// 只判 §3.2 写明的结构；返回全部违例，空表即合规。
pub fn validate(sbom_json: &str) -> Vec<Violation> {
    let mut out = Vec::new();
    let root = match json::parse(sbom_json) {
        Ok(root) if root.is_obj() => root,
        Ok(other) => {
            out.push(violation("$", format!("顶层是对象（实得 {}）", kind(&other))));
            return out;
        }
        Err(e) => {
            out.push(violation("$", format!("合法的 JSON（偏移 {} 处：{}）", e.offset, e.message)));
            return out;
        }
    };
    root_fields(&root, &mut out);
    out
}

fn root_fields(root: &Value, out: &mut Vec<Violation>) {
    is_const(root, "bomFormat", "CycloneDX", "", out);
    is_const(root, "specVersion", "1.5", "", out);
    if let Some(s) = is_str(root, "serialNumber", "", out) {
        if !s.starts_with("urn:uuid:") {
            out.push(violation("serialNumber", format!("以 urn:uuid: 起头（实得 {s:?}）")));
        }
    }
    match root.get("version") {
        Some(Value::Number(n)) if positive_int(n).is_some() => {}
        Some(Value::Number(n)) => out.push(violation("version", format!("正整数（实得 {n}）"))),
        Some(other) => out.push(violation("version", format!("正整数（实得 {}）", kind(other)))),
        None => out.push(violation("version", "在场且是正整数（缺席）")),
    }
    if let Some(meta) = need_obj(root, "metadata", "", out) {
        component_fields(meta, out);
    }
    components_fields(root, out);
}

fn component_fields(meta: &Value, out: &mut Vec<Violation>) {
    const P: &str = "metadata.component";
    let Some(comp) = need_obj(meta, "component", "metadata", out) else { return };
    is_const(comp, "type", "operating-system", P, out);
    is_str(comp, "name", P, out);
    is_str(comp, "version", P, out);
    if let Some(hashes) = comp.get("hashes") {
        match hashes.as_arr() {
            Some(items) => {
                for (i, hash) in items.iter().enumerate() {
                    let p = format!("{P}.hashes[{i}]");
                    if !hash.is_obj() {
                        out.push(violation(p, format!("对象（实得 {}）", kind(hash))));
                        continue;
                    }
                    is_const(hash, "alg", "SHA-256", &p, out);
                    if let Some(content) = is_str(hash, "content", &p, out) {
                        if !is_sha256_hex(content) {
                            out.push(violation(format!("{p}.content"), format!("64 位小写十六进制（实得 {content:?}）")));
                        }
                    }
                }
            }
            None => out.push(violation(format!("{P}.hashes"), format!("数组（实得 {}）", kind(hashes)))),
        }
    }
}

fn components_fields(root: &Value, out: &mut Vec<Violation>) {
    let Some(items) = root.get("components") else { return };
    let Some(items) = items.as_arr() else {
        out.push(violation("components", format!("数组（实得 {}）", kind(items))));
        return;
    };
    for (i, item) in items.iter().enumerate() {
        let p = format!("components[{i}]");
        if !item.is_obj() {
            out.push(violation(p, format!("对象（实得 {}）", kind(item))));
            continue;
        }
        is_str(item, "type", &p, out);
        let name = is_str(item, "name", &p, out);
        let version = is_str(item, "version", &p, out);
        licenses_fields(item, &p, out);
        // 期望值由 name 与 version 拼出来；两者自己已经记了违例时不再判 purl。
        if let (Some(name), Some(version)) = (name, version) {
            let want = format!("pkg:cargo/{name}@{version}");
            if let Some(purl) = is_str(item, "purl", &p, out) {
                if purl != want {
                    out.push(violation(format!("{p}.purl"), format!("{want:?}（实得 {purl:?}）")));
                }
            }
        }
    }
}

fn licenses_fields(item: &Value, p: &str, out: &mut Vec<Violation>) {
    let Some(licenses) = item.get("licenses") else { return };
    let Some(entries) = licenses.as_arr() else {
        out.push(violation(format!("{p}.licenses"), format!("数组（实得 {}）", kind(licenses))));
        return;
    };
    for (j, entry) in entries.iter().enumerate() {
        let lp = format!("{p}.licenses[{j}]");
        let Some(license) = need_obj(entry, "license", &lp, out) else { continue };
        match license.get("id") {
            Some(Value::Str(id)) if !id.is_empty() => {}
            Some(Value::Str(id)) => out.push(violation(format!("{lp}.license.id"), format!("非空字符串（实得 {id:?}）"))),
            Some(other) => out.push(violation(format!("{lp}.license.id"), format!("非空字符串（实得 {}）", kind(other)))),
            None => out.push(violation(format!("{lp}.license.id"), "在场且是非空字符串（缺席）")),
        }
    }
}

fn violation(path: impl Into<String>, expect: impl Into<String>) -> Violation {
    Violation { path: path.into(), expect: expect.into() }
}

/// 成员 `obj[key]` 必须在场且是对象，否则记一条；返回它本身。
fn need_obj<'a>(obj: &'a Value, key: &str, base: &str, out: &mut Vec<Violation>) -> Option<&'a Value> {
    match obj.get(key) {
        Some(v) if v.is_obj() => Some(v),
        Some(other) => {
            out.push(violation(join(base, key), format!("对象（实得 {}）", kind(other))));
            None
        }
        None => {
            out.push(violation(join(base, key), "在场且是对象（缺席）"));
            None
        }
    }
}

/// 成员 `obj[key]` 必须在场且是字符串，否则记一条；返回字符串本体。
fn is_str<'a>(obj: &'a Value, key: &str, base: &str, out: &mut Vec<Violation>) -> Option<&'a str> {
    match obj.get(key) {
        Some(Value::Str(s)) => Some(s),
        Some(other) => {
            out.push(violation(join(base, key), format!("字符串（实得 {}）", kind(other))));
            None
        }
        None => {
            out.push(violation(join(base, key), "在场且是字符串（缺席）"));
            None
        }
    }
}

/// 成员 `obj[key]` 必须是取值为 `want` 的字符串，否则记一条。
fn is_const(obj: &Value, key: &str, want: &str, base: &str, out: &mut Vec<Violation>) {
    if let Some(s) = is_str(obj, key, base, out) {
        if s != want {
            out.push(violation(join(base, key), format!("{want:?}（实得 {s:?}）")));
        }
    }
}

fn join(base: &str, key: &str) -> String {
    if base.is_empty() {
        key.to_string()
    } else {
        format!("{base}.{key}")
    }
}

fn kind(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "布尔",
        Value::Number(_) => "数字",
        Value::Str(_) => "字符串",
        Value::Arr(_) => "数组",
        Value::Obj(_) => "对象",
    }
}

/// JSON 整数字面量且大于 0（`1.0`、`1e0`、`-1`、`0` 都不算——前三个本就不是
/// u64 字面量，解析即拒）。
fn positive_int(text: &str) -> Option<u64> {
    text.parse::<u64>().ok().filter(|&n| n > 0)
}

fn is_sha256_hex(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

#[cfg(test)]
mod tests {
    use super::{Violation, validate};

    /// 设计 §3.2 的示例 JSON，逐字照抄——正样例；反样例都由它突变而来。
    const SAMPLE: &str = r#"{
  "bomFormat": "CycloneDX",
  "specVersion": "1.5",
  "serialNumber": "urn:uuid:67f47c2-1f92-466f-b4ad-3af2d1c7bf70",
  "version": 1,
  "metadata": {
    "timestamp": "2026-11-18T00:00:00Z",
    "tools": [{"vendor": "BerryOS", "name": "releng-bom-gen", "version": "1.0.0"}],
    "component": {
      "type": "operating-system",
      "name": "BerryOS",
      "version": "1.1.0-alpha",
      "hashes": [{"alg": "SHA-256", "content": "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"}]
    }
  },
  "components": [
    {
      "type": "library",
      "name": "meihe-kernel",
      "version": "1.1.0",
      "licenses": [{"license": {"id": "MIT"}}],
      "purl": "pkg:cargo/meihe-kernel@1.1.0"
    }
  ]
}"#;

    fn paths(text: &str) -> Vec<String> {
        validate(text).into_iter().map(|v| v.path).collect()
    }

    /// 应零违例。
    fn clean(text: &str) {
        let got = validate(text);
        assert!(got.is_empty(), "应零违例，实得 {got:?}；文本：{text}");
    }

    /// 把样例里的 `from` 换成 `to`；`from` 必须恰好出现一次，否则测试自己先红。
    fn mutated(from: &str, to: &str) -> String {
        assert_eq!(SAMPLE.matches(from).count(), 1, "样例里 {from:?} 应恰好出现一次");
        SAMPLE.replacen(from, to, 1)
    }

    /// 突变之后恰好一条违例，路径点名 `want`。
    fn only(from: &str, to: &str, want: &str) {
        let text = mutated(from, to);
        let got = validate(&text);
        let got_paths: Vec<String> = got.iter().map(|v| v.path.clone()).collect();
        assert_eq!(got_paths, vec![want.to_string()], "{from:?} -> {to:?}：{got:?}");
    }

    /// 删掉样例里含 `needle` 的那一行。它后面还有成员时连自己的尾逗号一起删；
    /// 它是末成员时改删前一行的尾逗号——结果仍是合法 JSON。
    fn without_line(needle: &str) -> String {
        let mut lines: Vec<String> = SAMPLE.lines().map(str::to_string).collect();
        let i = lines.iter().position(|l| l.contains(needle)).unwrap();
        let removed = lines.remove(i);
        if !removed.trim_end().ends_with(',') {
            let prev = &mut lines[i - 1];
            let comma = prev.trim_end().len() - 1;
            assert!(prev.ends_with(','), "前一行应以逗号收尾：{prev}");
            prev.truncate(comma);
        }
        lines.join("\n")
    }

    #[test]
    fn contract_example_passes() {
        clean(SAMPLE);
        clean(&SAMPLE.replace('\n', ""));
    }

    #[test]
    fn root_scalar_fields_are_named() {
        only(r#""bomFormat": "CycloneDX""#, r#""bomFormat": "SPDX""#, "bomFormat");
        only(r#""bomFormat": "CycloneDX""#, r#""bomFormat": 1"#, "bomFormat");
        assert_eq!(paths(&without_line("bomFormat")), vec!["bomFormat"]);
        only(r#""specVersion": "1.5""#, r#""specVersion": "1.6""#, "specVersion");
        only(r#""specVersion": "1.5""#, r#""specVersion": 1.5"#, "specVersion");
        only(r#""urn:uuid:67f47c2"#, r#""67f47c2"#, "serialNumber");
        only(r#""urn:uuid:67f47c2-1f92-466f-b4ad-3af2d1c7bf70""#, "\"\"", "serialNumber");
        only(r#""version": 1,"#, r#""version": 0,"#, "version");
        only(r#""version": 1,"#, r#""version": -1,"#, "version");
        only(r#""version": 1,"#, r#""version": 1.0,"#, "version");
        only(r#""version": 1,"#, r#""version": 1e0,"#, "version");
        only(r#""version": 1,"#, r#""version": "1","#, "version");
        assert_eq!(paths(&without_line(r#""version": 1"#)), vec!["version"]);
    }

    #[test]
    fn metadata_component_fields_are_named() {
        only(r#""type": "operating-system""#, r#""type": "library""#, "metadata.component.type");
        assert_eq!(paths(&without_line(r#""name": "BerryOS""#)), vec!["metadata.component.name"]);
        assert_eq!(paths(&without_line("1.1.0-alpha")), vec!["metadata.component.version"]);
        only(r#""component": {"#, r#""component": null, "z": {"#, "metadata.component");
        only(r#""metadata": {"#, r#""metadata": [], "z": {"#, "metadata");
    }

    #[test]
    fn hashes_entries_are_checked_index_by_index() {
        only(r#""alg": "SHA-256""#, r#""alg": "SHA-1""#, "metadata.component.hashes[0].alg");
        only("e3b0c442", "E3B0C442", "metadata.component.hashes[0].content");
        only("e3b0c442", "e3b0c44g", "metadata.component.hashes[0].content");
        only("2b855\"}", "2b85\"}", "metadata.component.hashes[0].content");
        only(r#""hashes": [{"#, r#""hashes": "x", "x": [{"#, "metadata.component.hashes");
        only(r#"[{"alg": "SHA-256""#, r#"[1, {"alg": "SHA-256""#, "metadata.component.hashes[0]");
        // 第二项合规不冲掉第一项的违例。
        let good = r#"{"alg": "SHA-256", "content": "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"}"#;
        only(&format!("{good}]"), &format!(r#"{{"alg": "SHA-256", "content": "00"}}, {good}]"#), "metadata.component.hashes[0].content");
        // 数组缺席不判。
        clean(&without_line("hashes"));
    }

    #[test]
    fn component_entries_are_checked_index_by_index() {
        assert_eq!(paths(&without_line(r#""type": "library""#)), vec!["components[0].type"]);
        assert_eq!(paths(&without_line(r#""name": "meihe-kernel""#)), vec!["components[0].name"]);
        assert_eq!(paths(&without_line(r#""version": "1.1.0","#)), vec!["components[0].version"]);
        only("meihe-kernel@1.1.0", "meihe-kernel@1.1.1", "components[0].purl");
        assert_eq!(paths(&without_line("purl")), vec!["components[0].purl"]);
        only(r#""components": ["#, r#""components": "x", "x": ["#, "components");
        only(r#""name": "meihe-kernel""#, r#""name": 1"#, "components[0].name");
        // 元素不是对象时只记元素自己，不往它的子字段上记。
        only("\"components\": [\n    {", "\"components\": [1,\n    {", "components[0]");
    }

    #[test]
    fn license_entries_need_a_non_empty_id() {
        only(r#"{"id": "MIT"}"#, r#"{"id": ""}"#, "components[0].licenses[0].license.id");
        only(r#"{"id": "MIT"}"#, r#"{"id": 1}"#, "components[0].licenses[0].license.id");
        only(r#"{"id": "MIT"}"#, r#"{"name": "MIT"}"#, "components[0].licenses[0].license.id");
        only(r#""license": {"id""#, r#""license": "MIT", "z": {"id""#, "components[0].licenses[0].license");
        only(r#""licenses": [{"#, r#""licenses": "MIT", "z": [{"#, "components[0].licenses");
        only(r#""licenses": [{"#, r#""licenses": [null, {"#, "components[0].licenses[0].license");
        // 数组缺席不判。
        clean(&without_line("licenses"));
    }

    #[test]
    fn metadata_tools_shape_is_not_judged() {
        let line = r#""tools": [{"vendor": "BerryOS", "name": "releng-bom-gen", "version": "1.0.0"}]"#;
        for tools in [
            r#""tools": {"components": [{"type": "application", "name": "berry-sbom", "version": "0.1.0"}]}"#,
            r#""tools": "anything""#,
            r#""tools": null"#,
        ] {
            clean(&mutated(line, tools));
        }
        clean(&without_line("tools"));
    }

    #[test]
    fn per_entry_arrays_may_be_absent_or_empty() {
        clean(&mutated(r#""components": ["#, r#""components": [], "x": ["#));
        let no_arrays = r#"{"bomFormat":"CycloneDX","specVersion":"1.5","serialNumber":"urn:uuid:x","version":1,
            "metadata":{"component":{"type":"operating-system","name":"BerryOS","version":"1"}},"components":[]}"#;
        clean(no_arrays);
    }

    #[test]
    fn violations_accumulate_in_document_order() {
        let text = r#"{"metadata":{"component":{"type":"library","name":1,"version":"1"}},"components":[]}"#;
        let got: Vec<String> = validate(text).into_iter().map(|v| v.path).collect();
        assert_eq!(got, ["bomFormat", "specVersion", "serialNumber", "version", "metadata.component.type", "metadata.component.name"]);
        let text = r#"{"components":[{"type":"library","name":"a","version":"1","licenses":[{"license":{"id":""}},{"license":{"id":"MIT"}}],"purl":"pkg:cargo/a@2"},
            {"version":"1","purl":"pkg:cargo/a@1"}]}"#;
        let got: Vec<String> = validate(text).into_iter().map(|v| v.path).collect();
        assert_eq!(got, [
            "bomFormat", "specVersion", "serialNumber", "version", "metadata",
            "components[0].licenses[0].license.id", "components[0].purl", "components[1].type", "components[1].name",
        ]);
        // name 缺席时期望值拼不出来，purl 不另记。
        let text = r#"{"components":[{"version":"1","purl":"pkg:cargo/@1"}]}"#;
        let got: Vec<String> = validate(text).into_iter().map(|v| v.path).collect();
        assert_eq!(got, ["bomFormat", "specVersion", "serialNumber", "version", "metadata", "components[0].type", "components[0].name"]);
    }

    #[test]
    fn absent_containers_are_reported_at_the_missing_member() {
        let head = r#"{"bomFormat":"CycloneDX","specVersion":"1.5","serialNumber":"urn:uuid:x","version":1,"#;
        assert_eq!(paths(&format!("{head}\"components\":[]}}")), vec!["metadata"]);
        assert_eq!(paths(&format!("{head}\"metadata\":{{}}}}")), vec!["metadata.component"]);
        assert_eq!(paths(&format!("{head}\"metadata\":{{\"component\":[]}}}}")), vec!["metadata.component"]);
    }

    #[test]
    fn malformed_json_is_one_violation_at_the_root() {
        for bad in [
            format!("{SAMPLE}x"),
            format!("{SAMPLE}{{}}"),
            "[]".to_string(),
            "null".to_string(),
            String::new(),
            SAMPLE.replace(r#""CycloneDX""#, "CycloneDX"),
            SAMPLE.replace(r#""specVersion": "1.5","#, r#""specVersion": "1.5""#),
            mutated(r#""version": 1,"#, r#""version": 01,"#),
        ] {
            let got = validate(&bad);
            assert_eq!(got.len(), 1, "{bad}");
            assert_eq!(got[0].path, "$", "{bad}");
            assert!(!got[0].expect.is_empty());
        }
        let v: Violation = validate("[]").remove(0);
        assert_eq!(v.expect, "顶层是对象（实得 数组）");
    }
}
