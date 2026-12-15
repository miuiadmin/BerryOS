//! Small, non-recursive `test` and `[` predicates over already expanded words.
//! No I/O, secondary expansion, allocation or filesystem capability required.

fn binary(left: &str, op: &str, right: &str) -> Option<bool> {
    match op {
        "=" => return Some(left == right),
        "!=" => return Some(left != right),
        _ => {}
    }
    let a = left.parse::<i64>().ok()?;
    let b = right.parse::<i64>().ok()?;
    match op {
        "-eq" => Some(a == b),
        "-ne" => Some(a != b),
        "-lt" => Some(a < b),
        "-le" => Some(a <= b),
        "-gt" => Some(a > b),
        "-ge" => Some(a >= b),
        _ => None,
    }
}

fn predicate(words: &[String]) -> Option<bool> {
    match words {
        [] => Some(false),
        [word] => Some(!word.is_empty()),
        [op, arg] => match op.as_str() {
            "-z" => Some(arg.is_empty()),
            "-n" => Some(!arg.is_empty()),
            _ => None,
        },
        [a, op, b] => binary(a, op, b),
        _ => None,
    }
}

/// Returns 0/1/2 for true/false/usage. The closing bracket is not part of EXPR.
pub fn status(args: &[String], bracket: bool) -> i32 {
    let words = match (bracket, args) {
        (true, [rest @ .., close]) if close == "]" => rest,
        (true, _) => return 2,
        (false, all) => all,
    };
    // Three-word equality takes precedence, so `test ! = !` is true.
    let result = match words {
        [bang, rest @ ..]
            if bang == "!"
                && !rest.is_empty()
                && !matches!(rest, [op, _] if op == "=" || op == "!=") =>
        {
            predicate(rest).map(|value| !value)
        }
        _ => predicate(words),
    };
    match result {
        Some(true) => 0,
        Some(false) => 1,
        None => 2,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(words: &[&str], expected: i32) {
        let mut args: Vec<_> = words.iter().map(|w| w.to_string()).collect();
        assert_eq!(status(&args, false), expected, "{words:?}");
        args.push("]".into());
        assert_eq!(status(&args, true), expected, "{words:?}");
    }

    #[test]
    fn empty_and_quoted_words_are_distinct() {
        check(&[], 1);
        check(&[""], 1);
        check(&[" "], 0);
        check(&["-z", ""], 0);
        check(&["-n", ""], 1);
        check(&["-e"], 0);
        check(&["-e", "path"], 2);
        check(&["a b", "=", "a b"], 0);
        check(&["a b", "!=", "a  b"], 0);
        check(&["$?", "=", "0"], 1);
        check(&["手表", "=", "手表"], 0);
    }

    #[test]
    fn numeric_order_and_limits() {
        for (op, expected) in [
            ("-eq", 1),
            ("-ne", 0),
            ("-lt", 0),
            ("-le", 0),
            ("-gt", 1),
            ("-ge", 1),
        ] {
            check(
                &["-9223372036854775808", op, "+9223372036854775807"],
                expected,
            );
            check(&["!", "-02", op, "01"], 1 - expected);
        }
        for op in ["-le", "-ge", "-eq"] {
            check(&["-0", op, "+00"], 0);
        }
        for bad in [
            "",
            " 1",
            "1 ",
            "--1",
            "0x8",
            "9223372036854775808",
            "-9223372036854775809",
        ] {
            check(&[bad, "-eq", "0"], 2);
            check(&["!", "0", "-ne", bad], 2);
        }
    }

    #[test]
    fn disambiguate_negation_and_brackets() {
        check(&["!"], 0);
        check(&["!", ""], 0);
        check(&["!", "=", "!"], 0);
        check(&["!", "!=", "!"], 1);
        check(&["!", "-z", ""], 1);
        check(&["!", "bad", "x"], 2);
        check(&["a", "-o", "b"], 2);
        check(&["!", "!", "a", "=", "b"], 2);
        assert_eq!(status(&[], true), 2);
        assert_eq!(status(&["a]".into()], true), 2);
        assert_eq!(status(&["]".into(), "x".into()], true), 2);
    }
}
