//! CLI 的纯面：参数怎么读、两个文件的内容怎么判。读文件、印字、退出去都在 bin（`src/main.rs`）。

use crate::compare_bytes;
use crate::manifest::compare_manifests;

/// 用法说明，bin 在用法错时印到标准错误。
pub const USAGE: &str = "用法：repro-diff <a> <b> [--manifests] [--json]\n  \
逐字节比对两个文件（「位对位比对」）；--manifests 改为对拍两份 manifest.txt v1；\n  \
--json 把报告写成一个 JSON 对象（全等时也写）。\n  \
退出码：0 两侧相等（印 PASS）；1 不等（印报告）；2 用法错或读不了文件。";

/// 两个旗标。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Options {
    /// 对拍 manifest 而不是逐字节比。
    pub manifests: bool,
    /// 报告写成 JSON。
    pub json: bool,
}

/// 退出码。流程图里的两个出口：「通过 G-REL-1 门禁」是 0，「拦截发布」是 1；2 是没比成。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Exit {
    /// 两侧相等。
    Pass,
    /// 两侧不等。
    Differ,
    /// 用法错或读不了文件。
    Fault,
}

impl Exit {
    /// 进程的退出码。
    pub const fn code(self) -> i32 {
        match self {
            Exit::Pass => 0,
            Exit::Differ => 1,
            Exit::Fault => 2,
        }
    }
}

/// 判完的结果：退出码与要印到标准输出的一段字（末尾带换行）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Verdict {
    /// 退出码。
    pub exit: Exit,
    /// 标准输出。
    pub out: String,
}

/// 读命令行参数：两个路径加任意次序的 `--manifests`、`--json`。少了、多了路径，或者有不认识的旗标，都是用法错，
/// 返回一句话的原因。
pub fn parse_args(args: &[String]) -> Result<(String, String, Options), String> {
    let mut paths: Vec<String> = Vec::new();
    let mut opts = Options { manifests: false, json: false };
    for a in args {
        match a.as_str() {
            "--manifests" => opts.manifests = true,
            "--json" => opts.json = true,
            other if other.starts_with("--") => return Err(format!("不认识的旗标 {other}")),
            other => paths.push(other.to_string()),
        }
    }
    match paths.len() {
        2 => Ok((paths.swap_remove(0), paths.swap_remove(0), opts)),
        1 => Err(format!("只给了一个路径：{}", paths[0])),
        0 => Err("没给要比的两个路径".to_string()),
        n => Err(format!("路径给多了：要两个，给了 {n}")),
    }
}

/// 判两侧的内容：相等退 0，不等退 1 并带报告。文本形是 PASS 或报告的文本；`--json` 时两端都写报告的 JSON。
pub fn judge(a: &[u8], b: &[u8], opts: Options) -> Verdict {
    let (equal, text, js) = if opts.manifests {
        let r = compare_manifests(a, b);
        (r.equal(), r.to_string(), r.to_json())
    } else {
        let r = compare_bytes(a, b);
        (r.equal(), r.to_string(), r.to_json())
    };
    let out = if opts.json {
        js + "\n"
    } else if equal {
        "PASS\n".to_string()
    } else {
        text
    };
    Verdict { exit: if equal { Exit::Pass } else { Exit::Differ }, out }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::format;
    use std::string::String;
    use std::string::ToString;
    use std::vec;
    use std::vec::Vec;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(ToString::to_string).collect()
    }

    #[test]
    fn arguments_are_two_paths_plus_flags_in_any_order() {
        let plain = Options { manifests: false, json: false };
        assert_eq!(parse_args(&args(&["a.img", "b.img"])), Ok(("a.img".to_string(), "b.img".to_string(), plain)));
        assert_eq!(
            parse_args(&args(&["--json", "a.img", "--manifests", "b.img"])),
            Ok(("a.img".to_string(), "b.img".to_string(), Options { manifests: true, json: true }))
        );
        assert_eq!(
            parse_args(&args(&["a.img", "b.img", "--manifests", "--manifests", "--json"])).map(|(_, _, o)| o),
            Ok(Options { manifests: true, json: true })
        );
        // 路径里有空格、有连字符、看着像数字，都还是路径
        assert_eq!(
            parse_args(&args(&["/tmp/my dir/x y.img", "-1"])).map(|(a, b, _)| (a, b)),
            Ok(("/tmp/my dir/x y.img".to_string(), "-1".to_string()))
        );
    }

    #[test]
    fn anything_else_is_a_usage_error() {
        for (list, why) in [
            (vec![], "没给"),
            (args(&["only.img"]), "只给了一个路径"),
            (args(&["a.img", "b.img", "c.img"]), "路径给多了"),
        ] {
            match parse_args(&list) {
                Err(e) => assert!(e.contains(why), "{e}"),
                Ok(x) => panic!("{list:?} 不该读得出来：{x:?}"),
            }
        }
        for bad in ["--manifets", "--JSON", "--", "--x"] {
            match parse_args(&args(&["a.img", "b.img", bad])) {
                Err(e) => assert!(e.contains(bad) && e.contains("不认识的旗标"), "{e}"),
                Ok(x) => panic!("{bad} 不该认：{x:?}"),
            }
        }
        assert_eq!(
            parse_args(&args(&["--json"])),
            Err("没给要比的两个路径".to_string()),
            "只有旗标、没有路径"
        );
    }

    #[test]
    fn equal_contents_pass_and_differing_contents_carry_the_report() {
        let plain = Options { manifests: false, json: false };
        let v = judge(b"same", b"same", plain);
        assert_eq!((v.exit, v.exit.code(), v.out.as_str()), (Exit::Pass, 0, "PASS\n"));
        let v = judge(b"", b"", plain);
        assert_eq!((v.exit.code(), v.out.as_str()), (0, "PASS\n"));
        let v = judge(b"hello world", b"hellp world", plain);
        assert_eq!((v.exit, v.exit.code()), (Exit::Differ, 1));
        assert_eq!(v.out, "bytes: DIFFER\nlen_a=11 len_b=11 differing=1\nfirst_diff=0x00000004\nranges=1 listed=1 truncated=false\n0x00000004-0x00000005 (1)\n");
        // 长度不等也是不等
        let v = judge(b"abc", b"abcd", plain);
        assert_eq!((v.exit.code(), v.out.contains("first_diff=0x00000003")), (1, true));
        // manifest 模式：同两份次序不同的 manifest，逐字节比与按路径配对都判不等——次序是格式的一部分
        let m = Options { manifests: true, json: false };
        let (a, b) = (manifest(&["/A", "/B"]), manifest(&["/B", "/A"]));
        assert_ne!(a, b);
        assert_eq!((judge(a.as_bytes(), b.as_bytes(), plain).exit.code()), 1, "逐字节比：两份不一样");
        let v = judge(a.as_bytes(), b.as_bytes(), m);
        assert_eq!(v.exit.code(), 1, "manifest 模式：次序是格式的一部分");
        assert!(v.out.contains("reordered=2"), "{}", v.out);
        let v = judge(a.as_bytes(), a.as_bytes(), m);
        assert_eq!((v.exit.code(), v.out.as_str()), (0, "PASS\n"));
        let b2 = manifest(&["/A", "/B"]).replace("/B", "/C");
        let v = judge(a.as_bytes(), b2.as_bytes(), m);
        assert_eq!((v.exit.code(), v.out.contains("path=/B"), v.out.contains("path=/C")), (1, true, true));
    }

    #[test]
    fn json_is_written_for_both_exits() {
        let j = Options { manifests: false, json: true };
        let v = judge(b"same", b"same", j);
        assert_eq!(
            (v.exit.code(), v.out.as_str()),
            (0, "{\"equal\":true,\"len_a\":4,\"len_b\":4,\"differing\":0,\"first_diff\":null,\"ranges_total\":0,\"ranges_truncated\":false,\"ranges\":[]}\n")
        );
        // 乙侧多出的尾巴接在同一段里：三个差异字节、一段
        let v = judge(b"ab", b"axcd", j);
        assert_eq!((v.exit.code(), v.out.as_str()), (1, "{\"equal\":false,\"len_a\":2,\"len_b\":4,\"differing\":3,\"first_diff\":1,\"ranges_total\":1,\"ranges_truncated\":false,\"ranges\":[{\"start\":1,\"end\":4}]}\n"));
        let m = Options { manifests: true, json: true };
        let a = manifest(&["/A", "/B"]);
        let v = judge(a.as_bytes(), a.as_bytes(), m);
        assert_eq!(v.exit.code(), 0);
        assert_eq!(
            v.out.trim_end(),
            "{\"equal\":true,\"header_a\":\"berryos-manifest v1 entries=02\",\"header_b\":\"berryos-manifest v1 entries=02\",\"trailer_a\":\"key_hash=none\",\"trailer_b\":\"key_hash=none\",\"items_a\":2,\"items_b\":2,\"reordered\":0,\"malformed_a\":0,\"malformed_b\":0,\"stray_a\":0,\"stray_b\":0,\"duplicate_a\":0,\"duplicate_b\":0,\"only_a\":[],\"only_b\":[],\"mismatch\":[],\"unterminated_a\":false,\"unterminated_b\":false}"
        );
        let b = manifest(&["/A"]);
        let v = judge(a.as_bytes(), b.as_bytes(), m);
        assert_eq!(v.exit.code(), 1);
        assert!(v.out.contains("\"items_a\":2,\"items_b\":1,") && v.out.contains("\"only_a\":[\"/B\"],\"only_b\":[],\"mismatch\":[],\"unterminated_a\":false"), "{}", v.out);
    }

    #[test]
    fn json_keeps_the_shape_of_truncated_tables_and_several_differences() {
        let j = Options { manifests: false, json: true };
        // 隔一个字节差一个：150 段，只列 64 段；段与段之间有逗号
        let a = vec![0u8; 300];
        let b: Vec<u8> = (0..300).map(|i| if i % 2 == 1 { 1 } else { 0 }).collect();
        let v = judge(&a, &b, j);
        assert!(v.out.contains("\"differing\":150,\"first_diff\":1,\"ranges_total\":150,\"ranges_truncated\":true,\"ranges\":[{\"start\":1,\"end\":2},{\"start\":3,\"end\":4}"), "{}", v.out);
        assert_eq!(v.out.matches("},{").count(), 63, "{}", v.out);
        assert!(v.out.ends_with("{\"start\":127,\"end\":128}]}\n"), "{}", v.out);
        // manifest：头行不同、一条哈希不同、一条其余字段不同、乙侧多一条
        const H2: &str = "785594f64f783cfaac356d9f75ba42d369e414e316ad1e8649b41090e6787526";
        let item = |path: &str, sha: &str, pr: u32| {
            format!("item path={path:<24} sha256={sha} size=000000000001 rollback_index=0 platform_revision={pr:010}\n")
        };
        let h = "f541874101876255b4baf3a739778d04cb9cba25ffa38b30bc1fb8b0701f2a45";
        let a = format!("berryos-manifest v1 entries=03\n{}{}{}key_hash=none\n", item("/A", h, 1), item("/B", h, 1), item("/C", h, 1));
        let b = format!(
            "berryos-manifest v1 entries=04\n{}{}{}{}key_hash=none\n",
            item("/A", h, 1),
            item("/B", H2, 1),
            item("/C", h, 2),
            item("/D", h, 1)
        );
        let v = judge(a.as_bytes(), b.as_bytes(), Options { manifests: true, json: true });
        assert_eq!(v.exit.code(), 1);
        assert!(
            v.out.contains("\"header_a\":\"berryos-manifest v1 entries=03\",\"header_b\":\"berryos-manifest v1 entries=04\","),
            "{}",
            v.out
        );
        assert!(v.out.contains("\"items_a\":3,\"items_b\":4,"), "{}", v.out);
        let want = format!(
            concat!(
                "\"only_a\":[],\"only_b\":[\"/D\"],\"mismatch\":[",
                "{{\"path\":\"/B\",\"sha256_a\":\"{h}\",\"sha256_b\":\"{H2}\",\"size_a\":\"000000000001\",\"size_b\":\"000000000001\",\"rest_differs\":false}},",
                "{{\"path\":\"/C\",\"sha256_a\":\"{h}\",\"sha256_b\":\"{h}\",\"size_a\":\"000000000001\",\"size_b\":\"000000000001\",\"rest_differs\":true}}],",
                "\"unterminated_a\":false,\"unterminated_b\":false}}\n"
            ),
            h = h,
            H2 = H2
        );
        assert!(v.out.contains(&want), "{}\n要有：{want}", v.out);
        // 用法错与读不了文件是同一个退出码，和两个出口都不同
        assert_eq!((Exit::Pass.code(), Exit::Differ.code(), Exit::Fault.code()), (0, 1, 2));
    }

    /// 与 `src/manifest.rs` 的测试同一个拼法（列宽凑不凑都读得出）。
    fn manifest(paths: &[&str]) -> String {
        let h = "f541874101876255b4baf3a739778d04cb9cba25ffa38b30bc1fb8b0701f2a45";
        let mut s = format!("berryos-manifest v1 entries={:02}\n", paths.len());
        for p in paths {
            s.push_str(&format!("item path={p:<24} sha256={h} size=000000000001 rollback_index=0 platform_revision=1\n"));
        }
        s.push_str("key_hash=none\n");
        s
    }
}
