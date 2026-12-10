//! berry-releng-attest——来源证明发射核（releng 总体设计 §4.2 第一条，
//! `.agents/plans/releng/design.md`「SLSA Level 3 来源验证」）：把制品的 sha256 与代码仓库的
//! commit 强绑定，发成 in-toto Statement v0.1 形的 JSON。
//!
//! 只做一件事：[`statement`] 是纯函数。四组输入全由调用方给，同样的输入必得出同样的字节
//! ——键序固定、紧凑排布、不带尾换行。不读时钟、不读随机源、不跑 git、不签名、不读文件、
//! 不用散列表（默认散列的密钥取自随机源）。摘要与 commit 的真伪归调用方（谁算的哈希、
//! 谁读的 git）；签名信封（DSSE）、`berry-sign` 调用与发布接线归 §4.2 等 owner 的那一条。
//!
//! # 格式依据
//!
//! 仓内没有 in-toto 与 SLSA provenance 的格式参考资料，以下逐条对官方规范，读于 2026-12-07
//! （in-toto 仓根树 `50bf01716982189898823e90586075f37cd9bb7d`）。
//!
//! - **Statement 层**：in-toto attestation 框架 v0.1.0，
//!   <https://github.com/in-toto/attestation/blob/main/spec/v0.1.0/README.md#statement>
//!   - `_type` _string (TypeURI), required_：「Always `https://in-toto.io/Statement/v0.1` for
//!     this version of the spec.」
//!   - `subject` _array of objects, required_；`subject[*].digest` _object (DigestSet),
//!     required_；`subject[*].name` _string, required_：「MUST be non-empty and unique within
//!     `subject`.」
//!   - `predicateType` _string (TypeURI), required_；`predicate` _object, optional_。
//!   - 键序照规范列字的次序：`_type`、`subject`、`predicateType`、`predicate`。
//!   - DigestSet（同仓 `spec/v0.1.0/field_types.md`）：「a JSON map from algorithm name to
//!     lowercase hex-encoded value」「It is RECOMMENDED to use at least `sha256` for
//!     compatibility between producers and consumers.」
//! - **predicate**：SLSA Provenance v1.0，<https://slsa.dev/provenance/v1.0>
//!   - 类型标识：「Always use the above string for `predicateType` rather than what is in the
//!     URL bar.」——即 `https://slsa.dev/provenance/v1`。
//!   - Build L1 必填：「REQUIRED for SLSA Build L1: `buildDefinition`, `runDetails`」「REQUIRED
//!     for SLSA Build L1: `buildType`, `externalParameters`」「REQUIRED for SLSA Build L1:
//!     `builder`」「REQUIRED for SLSA Build L1: `id`」。
//!   - 留空的依据：「Unset, null, and empty field values MUST be interpreted equivalently.」
//!   - 仓与 commit 的落位：「a build that takes a git repository URI as a parameter might record
//!     the specific git commit that the URI resolved to as a dependency.」——落在
//!     `buildDefinition.resolvedDependencies[]` 的 ResourceDescriptor（`uri` + `digest`）；同页
//!     0.2 → 1.0 迁移伪码也是 `{"uri": configSource.uri, "digest": configSource.digest}`，
//!     `digest` 的键名 `gitCommit` 取自同页的 ResourceDescriptor 摘要键表。
//!   - `gitCommit` 的值域（同仓 `spec/v1/digest_set.md`）：「The lowercase hex SHA-1 (40
//!     character) or SHA-256 (64 character) of a git commit, tree, blob, or tag object」。本核按
//!     设计条只收 40 位那一种（仓内 git 对象号是 SHA-1）。
//! - Statement 层与 predicate 各自独立版本（同仓 `spec/versioning.md`：「Predicate
//!   specifications are versioned independently from the Attestation Framework specification」）
//!   ——Statement v0.1 之下挂 Provenance v1 的 predicate 合规。
//!
//! # 本核落什么、不落什么
//!
//! 落三件事实：每个制品的名字与 sha256（`subject`）、仓与 commit（`resolvedDependencies` 的
//! 头一条）、builder 标识（`runDetails.builder.id`）。Build L1 必填而本核没有输入的两项——
//! `buildType` 与 `externalParameters`——按「空即未设」写成 `""` 与 `{}`：本核不知道构建模板与
//! 外部参数，不替调用方编。所以这样发出来的 provenance 只保证「这堆哈希出自这个仓的这个
//! commit、由这个 builder 发」，不构成 Build L1 的完整证明；缺的两项与时间戳归接线方。
//!
//! 自由文本（名字、仓标识、builder 标识）原样落、只转义 `"` 与 `\`：带 ASCII 控制字符
//! （0x00–0x1F、0x7F）的当场拒，不转义成 `\u` 形——制品名、URI 里出现控制字符只会是输入
//! 串了道，放过去是把错藏进签名负载。URI 的规范化（scheme 与 authority 小写等）是调用方的
//! 事，本核不解析 URI。

#![forbid(unsafe_code)]
#![deny(missing_docs)]

/// Statement 层的类型标识（in-toto Statement v0.1，规范定值）。
pub const STATEMENT_TYPE: &str = "https://in-toto.io/Statement/v0.1";

/// predicate 的类型标识（SLSA Provenance v1，规范定值）。
pub const PREDICATE_TYPE: &str = "https://slsa.dev/provenance/v1";

/// commit 的十六进制位数（git SHA-1 对象号）。
pub const COMMIT_HEX_LEN: usize = 40;

/// sha256 的十六进制位数。
pub const SHA256_HEX_LEN: usize = 64;

/// 拒收原因。多处以固定次序报第一处：commit → repo_uri → builder_id → subjects 自左向右
/// （同一条内：名空 → 名带控制字符 → 重名 → 摘要）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reject {
    /// `commit` 不是 40 位小写十六进制。
    Commit,
    /// `repo_uri` 为空。
    RepoUriEmpty,
    /// `repo_uri` 带 ASCII 控制字符（0x00–0x1F、0x7F）。
    RepoUriControl,
    /// `builder_id` 为空。
    BuilderIdEmpty,
    /// `builder_id` 带 ASCII 控制字符（0x00–0x1F、0x7F）。
    BuilderIdControl,
    /// `subjects` 为空：没有可绑定的制品。
    NoSubjects,
    /// 下标为此的 subject 名为空。
    NameEmpty(usize),
    /// 下标为此的 subject 名带 ASCII 控制字符（0x00–0x1F、0x7F）。
    NameControl(usize),
    /// 下标为此的 subject 名与前文某条重名。
    NameDuplicate(usize),
    /// 下标为此的 subject 的 sha256 不是 64 位小写十六进制。
    Digest(usize),
}

/// 发一条来源证明：in-toto Statement v0.1 形 JSON，predicate 为 SLSA Provenance v1。
///
/// `subjects` 的每条是（制品名，sha256 的小写十六进制）；输出里 `subject` 的次序与入参
/// 相同。十类拒收见 [`Reject`]；全数过门之后才动笔，不产出半截文本。
pub fn statement(
    subjects: &[(&str, &str)],
    commit: &str,
    repo_uri: &str,
    builder_id: &str,
) -> Result<String, Reject> {
    if !is_lower_hex(commit, COMMIT_HEX_LEN) {
        return Err(Reject::Commit);
    }
    if repo_uri.is_empty() {
        return Err(Reject::RepoUriEmpty);
    }
    if has_control(repo_uri) {
        return Err(Reject::RepoUriControl);
    }
    if builder_id.is_empty() {
        return Err(Reject::BuilderIdEmpty);
    }
    if has_control(builder_id) {
        return Err(Reject::BuilderIdControl);
    }
    if subjects.is_empty() {
        return Err(Reject::NoSubjects);
    }
    for (i, (name, digest)) in subjects.iter().enumerate() {
        if name.is_empty() {
            return Err(Reject::NameEmpty(i));
        }
        if has_control(name) {
            return Err(Reject::NameControl(i));
        }
        if subjects[..i].iter().any(|(earlier, _)| earlier == name) {
            return Err(Reject::NameDuplicate(i));
        }
        if !is_lower_hex(digest, SHA256_HEX_LEN) {
            return Err(Reject::Digest(i));
        }
    }

    let words = subjects.iter().fold(0usize, |acc, (name, _)| {
        acc.saturating_add(name.len()).saturating_add(SHA256_HEX_LEN + 48)
    });
    let fixed = STATEMENT_TYPE.len() + PREDICATE_TYPE.len() + COMMIT_HEX_LEN + 176;
    let mut out = String::with_capacity(
        words.saturating_add(fixed).saturating_add(repo_uri.len()).saturating_add(builder_id.len()),
    );

    out.push_str("{\"_type\":\"");
    out.push_str(STATEMENT_TYPE);
    out.push_str("\",\"subject\":[");
    for (i, (name, digest)) in subjects.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str("{\"name\":");
        push_quoted(&mut out, name);
        out.push_str(",\"digest\":{\"sha256\":\"");
        out.push_str(digest);
        out.push_str("\"}}");
    }
    out.push_str("],\"predicateType\":\"");
    out.push_str(PREDICATE_TYPE);
    out.push_str("\",\"predicate\":{\"buildDefinition\":{\"buildType\":\"\",\"externalParameters\":{},\"resolvedDependencies\":[{\"uri\":");
    push_quoted(&mut out, repo_uri);
    out.push_str(",\"digest\":{\"gitCommit\":\"");
    out.push_str(commit);
    out.push_str("\"}}]},\"runDetails\":{\"builder\":{\"id\":");
    push_quoted(&mut out, builder_id);
    out.push_str("}}}}");
    Ok(out)
}

/// 恰为 `len` 位、全在 `0-9a-f` 之内。
fn is_lower_hex(s: &str, len: usize) -> bool {
    s.len() == len && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// 带 ASCII 控制字符（0x00–0x1F、0x7F）。多字节 UTF-8 的每个字节都 ≥ 0x80，不会落进这
/// 两个区间，非 ASCII 字符不被误判。
fn has_control(s: &str) -> bool {
    s.bytes().any(|b| b < 0x20 || b == 0x7F)
}

/// 带引号落一个 JSON 字符串。调用前已拒控制字符，所以只需转义 `"` 与 `\`。
fn push_quoted(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            _ => out.push(c),
        }
    }
    out.push('"');
}

#[cfg(test)]
mod tests {
    use super::*;

    // 期望值全部手写手算：规范列字的次序、手写的 40 / 64 位十六进制，不从被测物推导。

    /// 手写的 64 位小写十六进制（sha256 的形）：`0123456789abcdef` 重复四遍。
    const A: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    /// 手写的另一份 64 位小写十六进制：`ffff0000` 重复八遍。
    const B: &str = "ffff0000ffff0000ffff0000ffff0000ffff0000ffff0000ffff0000ffff0000";
    /// 手写的 40 位小写十六进制（git SHA-1 的形）：`0123456789abcdef` 两遍加 `01234567`。
    const C: &str = "0123456789abcdef0123456789abcdef01234567";
    const REPO: &str = "https://github.com/berryos/berry";
    const BUILDER: &str = "https://ci.berryos.example/berry-releng";

    /// 手写的骨架：Statement 头（到 `subject` 数组开头）。
    const HEAD: &str = r#"{"_type":"https://in-toto.io/Statement/v0.1","subject":["#;
    /// 手写的骨架：`subject` 数组收尾到 predicate 的仓标识之前。
    const MID: &str = r#"],"predicateType":"https://slsa.dev/provenance/v1","predicate":{"buildDefinition":{"buildType":"","externalParameters":{},"resolvedDependencies":[{"uri":"#;

    #[test]
    fn golden_one_subject() {
        assert_eq!((A.len(), B.len(), C.len()), (64, 64, 40), "夹具自身的位数");
        let out = statement(&[("berry.iso", A)], C, REPO, BUILDER).unwrap();
        assert_eq!(
            out,
            r#"{"_type":"https://in-toto.io/Statement/v0.1","subject":[{"name":"berry.iso","digest":{"sha256":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"}}],"predicateType":"https://slsa.dev/provenance/v1","predicate":{"buildDefinition":{"buildType":"","externalParameters":{},"resolvedDependencies":[{"uri":"https://github.com/berryos/berry","digest":{"gitCommit":"0123456789abcdef0123456789abcdef01234567"}}]},"runDetails":{"builder":{"id":"https://ci.berryos.example/berry-releng"}}}}"#
        );
    }

    #[test]
    fn golden_two_subjects() {
        let out = statement(&[("a.bin", A), ("b.bin", B)], C, REPO, BUILDER).unwrap();
        assert_eq!(
            out,
            r#"{"_type":"https://in-toto.io/Statement/v0.1","subject":[{"name":"a.bin","digest":{"sha256":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"}},{"name":"b.bin","digest":{"sha256":"ffff0000ffff0000ffff0000ffff0000ffff0000ffff0000ffff0000ffff0000"}}],"predicateType":"https://slsa.dev/provenance/v1","predicate":{"buildDefinition":{"buildType":"","externalParameters":{},"resolvedDependencies":[{"uri":"https://github.com/berryos/berry","digest":{"gitCommit":"0123456789abcdef0123456789abcdef01234567"}}]},"runDetails":{"builder":{"id":"https://ci.berryos.example/berry-releng"}}}}"#
        );
    }

    #[test]
    fn same_input_twice_is_byte_identical() {
        // 同一份输入发一千次逐字节相同；另起一份内容相等的输入（不同的 String 实例）也相同。
        let first = statement(&[("berry.iso", A), ("initrd.bin", B)], C, REPO, BUILDER).unwrap();
        for _ in 0..1000 {
            assert_eq!(
                statement(&[("berry.iso", A), ("initrd.bin", B)], C, REPO, BUILDER).unwrap().as_bytes(),
                first.as_bytes()
            );
        }
        let names = ["berry.iso".to_string(), "initrd.bin".to_string()];
        let digests = [A.to_string(), B.to_string()];
        let pair = [(names[0].as_str(), digests[0].as_str()), (names[1].as_str(), digests[1].as_str())];
        let again = statement(&pair, &C.to_string(), &REPO.to_string(), &BUILDER.to_string()).unwrap();
        assert_eq!(again.as_bytes(), first.as_bytes());
        assert!(!again.ends_with('\n'), "不带尾换行");
    }

    #[test]
    fn key_order_is_fixed() {
        // 规范列字的次序。名字里不带这些键词，所以按首次出现的位置比即可。
        let out = statement(&[("one", A), ("two", B)], C, REPO, BUILDER).unwrap();
        let keys = [
            r#""_type":"#,
            r#""subject":["#,
            r#""name":"#,
            r#""digest":{"sha256":""#,
            r#""predicateType":"#,
            r#""predicate":{"#,
            r#""buildDefinition":{"#,
            r#""buildType":""#,
            r#""externalParameters":{"#,
            r#""resolvedDependencies":[{"#,
            r#""uri":"#,
            r#""digest":{"gitCommit":""#,
            r#""runDetails":{"#,
            r#""builder":{"#,
            r#""id":"#,
        ];
        let mut at = 0usize;
        for key in keys {
            let found = out[at..].find(key).unwrap_or_else(|| panic!("缺键或次序错：{key}"));
            at += found + key.len();
        }
        // 末一个键之后只剩 builder 标识与收尾的四个括号（builder、runDetails、predicate、根）。
        assert_eq!(&out[at..], "\"https://ci.berryos.example/berry-releng\"}}}}");
    }

    #[test]
    fn key_set_is_exact_and_compact() {
        // 每个键恰好出现这么多次：没有多余的键，也没有漏掉的键。
        let out = statement(&[("one", A), ("two", B)], C, REPO, BUILDER).unwrap();
        let expect: &[(&str, usize)] = &[
            (r#""_type":"#, 1),
            (r#""subject":["#, 1),
            (r#""name":"#, 2),
            (r#""sha256":"#, 2),
            (r#""predicateType":"#, 1),
            (r#""predicate":{"#, 1),
            (r#""buildDefinition":{"#, 1),
            (r#""buildType":""#, 1),
            (r#""externalParameters":{"#, 1),
            (r#""resolvedDependencies":[{"#, 1),
            (r#""uri":"#, 1),
            (r#""gitCommit":"#, 1),
            (r#""runDetails":{"#, 1),
            (r#""builder":{"#, 1),
            (r#""id":"#, 1),
            (r#""digest":{"#, 3),
        ];
        for (key, n) in expect {
            assert_eq!(out.matches(key).count(), *n, "键 {key}");
        }
        // 括号配平（手数）：花括号开 12 关 12——根、两条 subject 各带一个 digest 对象（4）、
        // predicate、buildDefinition、externalParameters、依赖条目与其 digest、runDetails、
        // builder；方括号两开两关——subject 与 resolvedDependencies。深度不落负、收尾归零。
        let mut depth = 0i32;
        for c in out.chars() {
            match c {
                '{' => depth += 1,
                '}' => depth -= 1,
                _ => {}
            }
            assert!(depth >= 0, "先关后开：{out}");
        }
        assert_eq!(depth, 0, "收尾归零：{out}");
        assert_eq!((out.matches('{').count(), out.matches('}').count()), (12, 12));
        assert_eq!((out.matches('[').count(), out.matches(']').count()), (2, 2));
        assert!(out.starts_with('{') && out.ends_with('}'));
        assert!(out.is_ascii(), "ASCII 入参只出 ASCII");
        assert!(!out.contains(char::is_whitespace), "紧凑排布：无空白");
        assert!(!out.contains('\\'), "ASCII 入参不产生转义");
    }

    #[test]
    fn subject_order_follows_input() {
        let ab = statement(&[("a.bin", A), ("b.bin", B)], C, REPO, BUILDER).unwrap();
        let ba = statement(&[("b.bin", B), ("a.bin", A)], C, REPO, BUILDER).unwrap();
        let (ab_subj, ab_rest) = ab.split_once(MID).unwrap();
        let (ba_subj, ba_rest) = ba.split_once(MID).unwrap();
        assert_eq!(ba_rest, ab_rest, "predicate 不随 subject 次序变");
        let two = |first: &str, d1: &str, second: &str, d2: &str| {
            let mut s = String::from(HEAD);
            s.push_str(r#"{"name":""#);
            s.push_str(first);
            s.push_str(r#"","digest":{"sha256":""#);
            s.push_str(d1);
            s.push_str(r#""}},{"name":""#);
            s.push_str(second);
            s.push_str(r#"","digest":{"sha256":""#);
            s.push_str(d2);
            s.push_str(r#""}}"#);
            s
        };
        assert_eq!(ab_subj, two("a.bin", A, "b.bin", B));
        assert_eq!(ba_subj, two("b.bin", B, "a.bin", A));
        assert_ne!(ab, ba);
    }

    #[test]
    fn rejects_commit_that_is_not_40_lowercase_hex() {
        let one: &[(&str, &str)] = &[("one", A)];
        for bad in [
            "",
            "0123456789abcdef0123456789abcdef0123456",    // 39 位
            "0123456789abcdef0123456789abcdef012345678",   // 41 位
            "0123456789ABCDEF0123456789abcdef01234567",    // 40 位但大写
            "0123456789abcdef0123456789abcdef0123456x",    // 40 位但末位非十六进制
            "g123456789abcdef0123456789abcdef0123456",     // 40 位但首位非十六进制
            "0123456789abcdef0123456789abcdef01234567 ",   // 尾空格
            "0123456789abcdef0123456789abcdef01234567\n",  // 尾换行
            " 123456789abcdef0123456789abcdef01234567",    // 首空格
            "0123456789abcdef0123456789abcdef01234567\u{feff}", // 尾零宽字符
            "0123456789abcdef0123456789abcdef01234567\u{7f}", // 尾 DEL
        ] {
            assert_eq!(statement(one, bad, REPO, BUILDER), Err(Reject::Commit), "{bad:?}");
        }
        // 全 0 与全 f 是合法的 40 位十六进制：照收（哈希的值不归本核判）。
        assert!(statement(one, &"0".repeat(40), REPO, BUILDER).is_ok());
        assert!(statement(one, &"f".repeat(40), REPO, BUILDER).is_ok());
    }

    #[test]
    fn rejects_digest_that_is_not_64_lowercase_hex() {
        for bad in [
            "",
            "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcde",  // 63 位
            "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0", // 65 位
            "0123456789ABCDEF0123456789abcdef0123456789abcdef0123456789abcdef",  // 64 位但大写
            "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdeg",  // 64 位但末位非十六进制
            "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcde ",  // 64 位但尾空格
            "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcd\t",   // 64 位但尾制表
        ] {
            assert_eq!(statement(&[("one", bad)], C, REPO, BUILDER), Err(Reject::Digest(0)), "{bad:?}");
        }
        // 报的是出错那一条的下标。
        assert_eq!(
            statement(&[("one", A), ("two", B), ("three", "ff")], C, REPO, BUILDER),
            Err(Reject::Digest(2))
        );
        assert!(statement(&[("one", &"0".repeat(64))], C, REPO, BUILDER).is_ok());
        assert!(statement(&[("one", &"f".repeat(64))], C, REPO, BUILDER).is_ok());
    }

    #[test]
    fn rejects_empty_or_duplicate_names() {
        // 规范：「MUST be non-empty and unique within `subject`」。
        assert_eq!(statement(&[("", A)], C, REPO, BUILDER), Err(Reject::NameEmpty(0)));
        assert_eq!(statement(&[("one", A), ("", B)], C, REPO, BUILDER), Err(Reject::NameEmpty(1)));
        assert_eq!(statement(&[("one", A), ("one", B)], C, REPO, BUILDER), Err(Reject::NameDuplicate(1)));
        assert_eq!(
            statement(&[("one", A), ("two", B), ("one", A)], C, REPO, BUILDER),
            Err(Reject::NameDuplicate(2))
        );
        // 重名即便摘要相同也拒：两条同一个名字在 subject 里分不开。
        assert_eq!(statement(&[("one", A), ("one", A)], C, REPO, BUILDER), Err(Reject::NameDuplicate(1)));
        // 名字无意义时规范建议用 `_`：照收。
        assert!(statement(&[("_", A)], C, REPO, BUILDER).is_ok());
        // 大小写不同是不同的名字。
        assert!(statement(&[("a.bin", A), ("A.bin", B)], C, REPO, BUILDER).is_ok());
    }

    #[test]
    fn rejects_empty_subject_list() {
        // 空清单绑不定任何制品：规范的处理模型在「artifactNames 为空」时拒。
        assert_eq!(statement(&[], C, REPO, BUILDER), Err(Reject::NoSubjects));
    }

    #[test]
    fn rejects_empty_repo_uri_or_builder_id() {
        let one: &[(&str, &str)] = &[("one", A)];
        assert_eq!(statement(one, C, "", BUILDER), Err(Reject::RepoUriEmpty));
        assert_eq!(statement(one, C, REPO, ""), Err(Reject::BuilderIdEmpty));
        // 非空即收：不解析 URI、不查 scheme 大小写——归调用方。
        assert!(statement(one, C, "git+https://github.com/berryos/berry", BUILDER).is_ok());
        assert!(statement(one, C, "pkg:github/berryos/berry", "berry-releng.local").is_ok());
    }

    #[test]
    fn rejects_control_characters_in_free_text() {
        let one: &[(&str, &str)] = &[("one", A)];
        assert_eq!(statement(&[("one\n", A)], C, REPO, BUILDER), Err(Reject::NameControl(0)));
        assert_eq!(statement(&[("one", A), ("tw\to", B)], C, REPO, BUILDER), Err(Reject::NameControl(1)));
        assert_eq!(statement(&[("\u{0}", A)], C, REPO, BUILDER), Err(Reject::NameControl(0)));
        assert_eq!(statement(&[("\u{1f}", A)], C, REPO, BUILDER), Err(Reject::NameControl(0)));
        assert_eq!(statement(&[("\u{7f}", A)], C, REPO, BUILDER), Err(Reject::NameControl(0)));
        assert_eq!(statement(one, C, "https://x/\n", BUILDER), Err(Reject::RepoUriControl));
        assert_eq!(statement(one, C, "\t", BUILDER), Err(Reject::RepoUriControl));
        assert_eq!(statement(one, C, REPO, "https://b\u{0}"), Err(Reject::BuilderIdControl));
        assert_eq!(statement(one, C, REPO, "\u{b}"), Err(Reject::BuilderIdControl));
        // 不转义成 `\u` 形放行：ASCII 控制字符（0x00–0x1F、0x7F）逐个必拒。
        for b in (0u8..=0x1F).chain(std::iter::once(0x7F)) {
            let c = char::from(b);
            let name = format!("a{c}b");
            assert_eq!(statement(&[(name.as_str(), A)], C, REPO, BUILDER), Err(Reject::NameControl(0)), "0x{b:02x}");
            let repo = format!("https://x/{c}");
            assert_eq!(statement(one, C, &repo, BUILDER), Err(Reject::RepoUriControl), "0x{b:02x}");
            let builder = format!("https://b/{c}");
            assert_eq!(statement(one, C, REPO, &builder), Err(Reject::BuilderIdControl), "0x{b:02x}");
        }
        // 空格与 NBSP 不是控制字符：照收。
        assert!(statement(&[("a b", A)], C, REPO, BUILDER).is_ok());
        assert!(statement(&[("\u{a0}", A)], C, REPO, BUILDER).is_ok());
    }

    /// 取 `out` 里第 `i` 个 subject 的名字记号（带引号）。
    fn name_token<'a>(out: &'a str, i: usize) -> &'a str {
        let mut from = 0;
        let mut start = 0;
        for _ in 0..=i {
            start = out[from..].find(r#""name":"#).unwrap() + from + r#""name":"#.len();
            from = start;
        }
        let end = out[start..].find(r#","digest""#).unwrap() + start;
        &out[start..end]
    }

    #[test]
    fn escapes_only_quote_and_backslash() {
        let name = "he said \"hi\" \\ path/dir/浆果.bin";
        let out = statement(&[(name, A)], C, "git+https://x/y", "https://b").unwrap();
        assert_eq!(name_token(&out, 0), "\"he said \\\"hi\\\" \\\\ path/dir/浆果.bin\"");
        // 仓标识与 builder 标识同一律。
        let out = statement(&[("one", A)], C, "a\"b\\c", "d\\e\"f").unwrap();
        assert!(out.contains(r#"{"uri":"a\"b\\c","digest":{"gitCommit":"#), "{out}");
        assert!(out.ends_with(r#"{"builder":{"id":"d\\e\"f"}}}}"#), "{out}");
        // `\` 紧挨收尾引号：转义后的三个字符再接引号，拆回去仍是两个字符。
        let out = statement(&[("\\\"", A)], C, REPO, BUILDER).unwrap();
        assert_eq!(name_token(&out, 0), "\"\\\\\\\"\"");
        assert!(out.contains(r#""}}],"predicateType""#), "{out}");
    }

    #[test]
    fn reject_order_is_fixed() {
        // 多处以固定次序报第一处：commit → repo_uri → builder_id → subjects 自左向右。
        assert_eq!(statement(&[("", "bad")], "bad", "", ""), Err(Reject::Commit));
        assert_eq!(statement(&[("", "bad")], C, "", ""), Err(Reject::RepoUriEmpty));
        assert_eq!(statement(&[("", "bad")], C, "\n", ""), Err(Reject::RepoUriControl));
        assert_eq!(statement(&[("", "bad")], C, REPO, ""), Err(Reject::BuilderIdEmpty));
        assert_eq!(statement(&[], C, REPO, "\n"), Err(Reject::BuilderIdControl));
        assert_eq!(statement(&[], C, REPO, BUILDER), Err(Reject::NoSubjects));
        // 同一条内：名空 → 名带控制字符 → 重名 → 摘要；靠左的条先报。
        assert_eq!(statement(&[("", "bad"), ("", "bad")], C, REPO, BUILDER), Err(Reject::NameEmpty(0)));
        assert_eq!(statement(&[("\n", "bad")], C, REPO, BUILDER), Err(Reject::NameControl(0)));
        assert_eq!(statement(&[("x", "bad"), ("x", "bad")], C, REPO, BUILDER), Err(Reject::Digest(0)));
        assert_eq!(statement(&[("x", A), ("x", "bad")], C, REPO, BUILDER), Err(Reject::NameDuplicate(1)));
        assert_eq!(statement(&[("x", A), ("y", A), ("x", "bad")], C, REPO, BUILDER), Err(Reject::NameDuplicate(2)));
        assert_eq!(statement(&[("x", A), ("", "bad")], C, REPO, BUILDER), Err(Reject::NameEmpty(1)));
    }

    /// 测试自带的独立判法（不借被测物的函数）：十六进制按字符类判，重名按位置比。
    fn independent_accepts(subjects: &[(&str, &str)], commit: &str, repo: &str, builder: &str) -> bool {
        let lower_hex = |s: &str, n: usize| {
            let chars: Vec<char> = s.chars().collect();
            chars.len() == n && chars.iter().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        };
        let clean = |s: &str| !s.chars().any(|c| (c as u32) < 0x20 || c as u32 == 0x7F);
        lower_hex(commit, 40)
            && !repo.is_empty()
            && clean(repo)
            && !builder.is_empty()
            && clean(builder)
            && !subjects.is_empty()
            && subjects.iter().enumerate().all(|(i, (name, digest))| {
                !name.is_empty()
                    && clean(name)
                    && lower_hex(digest, 64)
                    && !subjects[..i].iter().any(|(earlier, _)| earlier == name)
            })
    }

    /// 测试自带的取串：从 `s` 头上取一个 JSON 字符串，只认 `\"` 与 `\\` 两种转义，
    /// 别的转义、裸控制字符、没封口一律判坏。
    fn take_string(s: &str) -> Option<(String, &str)> {
        let mut rest = s.strip_prefix('"')?;
        let mut out = String::new();
        loop {
            let c = rest.chars().next()?;
            rest = &rest[c.len_utf8()..];
            match c {
                '"' => return Some((out, rest)),
                '\\' => {
                    let e = rest.chars().next()?;
                    rest = &rest[e.len_utf8()..];
                    match e {
                        '"' => out.push('"'),
                        '\\' => out.push('\\'),
                        _ => return None,
                    }
                }
                _ => {
                    if (c as u32) < 0x20 || c as u32 == 0x7F {
                        return None;
                    }
                    out.push(c);
                }
            }
        }
    }

    /// 测试自带的拆回：按手写的骨架把整条输出拆成（subjects，commit，repo，builder）。
    /// 多一个字节、少一个字节、次序不对都拆不回。
    fn parse_back(out: &str) -> Option<(Vec<(String, String)>, String, String, String)> {
        let mut rest = out.strip_prefix(HEAD)?;
        let mut subjects = Vec::new();
        loop {
            rest = rest.strip_prefix(r#"{"name":"#)?;
            let (name, r) = take_string(rest)?;
            rest = r.strip_prefix(r#","digest":{"sha256":"#)?;
            let (digest, r) = take_string(rest)?;
            rest = r.strip_prefix("}}")?;
            subjects.push((name, digest));
            // subject 之间只有一个逗号：每条自带花括号。
            match rest.strip_prefix(",") {
                Some(r) => rest = r,
                None => break,
            }
        }
        rest = rest.strip_prefix(MID)?;
        let (repo, r) = take_string(rest)?;
        rest = r.strip_prefix(r#","digest":{"gitCommit":"#)?;
        let (commit, r) = take_string(rest)?;
        rest = r.strip_prefix(r#"}}]},"runDetails":{"builder":{"id":"#)?;
        let (builder, r) = take_string(rest)?;
        rest = r.strip_prefix("}}}}")?;
        if !rest.is_empty() {
            return None;
        }
        Some((subjects, commit, repo, builder))
    }

    #[test]
    fn test_only_parser_reads_the_golden() {
        // 先证明拆回器自己读得懂手写的金样：读不出就是拆回器写坏了，不是被测物的问题。
        let golden = statement(&[("a\"b\\c", A), ("浆果.bin", B)], C, "git+https://x/y", "d\\e\"f").unwrap();
        let back = parse_back(&golden).unwrap();
        assert_eq!(
            back,
            (
                vec![
                    ("a\"b\\c".to_string(), A.to_string()),
                    ("浆果.bin".to_string(), B.to_string())
                ],
                C.to_string(),
                "git+https://x/y".to_string(),
                "d\\e\"f".to_string()
            )
        );
        // 拆回器对坏形不将就：尾随一个字节、少一个括号、键序颠倒都拆不回。
        let one = statement(&[("one", A)], C, REPO, BUILDER).unwrap();
        assert!(parse_back(&format!("{one} ")).is_none());
        assert!(parse_back(&one[..one.len() - 1]).is_none());
        assert!(parse_back(&one.replace(r#""predicateType":"https://slsa.dev/provenance/v1","predicate":{"#, r#""predicate":{"predicateType":"https://slsa.dev/provenance/v1","#)).is_none());
    }

    #[test]
    fn soup_is_total_and_matches_independent_verdict() {
        // 字节汤：对合法基线做零到两处扰动，四组输入各来一份。每一次调用要么正常返回。
        // 收下的必须拆得回去，收与拒必须与测试自带的独立判法逐次同判。
        struct Soup(u64);
        impl Soup {
            fn next(&mut self) -> u64 {
                self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                self.0 >> 33
            }
            fn below(&mut self, n: u64) -> usize {
                (self.next() % n) as usize
            }
        }
        const ALPHABET: &[char] = &[
            '0', '1', '9', 'a', 'f', 'A', 'F', 'g', 'z', '-', '_', '.', '/', ':', ' ', '"', '\\', '\n', '\0',
            '\u{1f}', '\u{7f}', 'é', '浆',
        ];
        fn perturb(soup: &mut Soup, base: &str) -> String {
            let mut v: Vec<char> = base.chars().collect();
            for _ in 0..soup.below(3) {
                let c = ALPHABET[soup.below(ALPHABET.len() as u64)];
                let pos = soup.below(v.len() as u64 + 1);
                match soup.below(4) {
                    0 => {
                        if !v.is_empty() {
                            let at = pos.min(v.len() - 1);
                            v[at] = c;
                        }
                    }
                    1 => v.insert(pos, c),
                    2 => {
                        if pos < v.len() {
                            v.remove(pos);
                        }
                    }
                    _ => v.push(c),
                }
            }
            v.into_iter().collect()
        }

        let mut soup = Soup(0x2026_1207_be55_a011);
        let (mut ok, mut rejected) = (0usize, 0usize);
        for _ in 0..20_000 {
            let names = [perturb(&mut soup, "berry.iso"), perturb(&mut soup, ""), perturb(&mut soup, "a")];
            let digests = [perturb(&mut soup, A), perturb(&mut soup, B), perturb(&mut soup, &"0".repeat(64))];
            let n = soup.below(4);
            let subjects: Vec<(&str, &str)> = names[..n]
                .iter()
                .map(|s| s.as_str())
                .zip(digests[..n].iter().map(|s| s.as_str()))
                .collect();
            let commit = perturb(&mut soup, C);
            let repo = perturb(&mut soup, REPO);
            let builder = perturb(&mut soup, BUILDER);
            let verdict = statement(&subjects, &commit, &repo, &builder);
            if let Ok(out) = &verdict {
                ok += 1;
                let want = (
                    subjects.iter().map(|(n, d)| (n.to_string(), d.to_string())).collect::<Vec<_>>(),
                    commit.clone(),
                    repo.clone(),
                    builder.clone(),
                );
                assert_eq!(parse_back(out), Some(want), "收下的拆不回去：{out:?}");
            } else {
                rejected += 1;
            }
            assert_eq!(
                matches!(verdict, Ok(_)),
                independent_accepts(&subjects, &commit, &repo, &builder),
                "与独立判法不同判：{subjects:?} {commit:?} {repo:?} {builder:?} → {verdict:?}"
            );
        }
        assert!(ok >= 64 && rejected >= 1000, "两支都得走到：收 {ok}、拒 {rejected}");
    }
}
