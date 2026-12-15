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

/// The guest supplies only the metadata required by the four file tests.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Entry {
    Missing,
    Directory,
    File(u64),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueryError {
    NoHandle,
    Failed,
}

/// Pure entry for callers without file authority.
pub fn status(args: &[String], bracket: bool) -> i32 {
    evaluate(args, bracket, |_| Err(QueryError::NoHandle)).unwrap_or(2)
}

/// Query failures are not false predicates: `!` must never turn them into success.
pub fn evaluate(
    args: &[String],
    bracket: bool,
    lookup: impl FnOnce(&str) -> Result<Entry, QueryError>,
) -> Result<i32, QueryError> {
    let words = match (bracket, args) {
        (true, [rest @ .., close]) if close == "]" => rest,
        (true, _) => return Ok(2),
        (false, all) => all,
    };
    let (negate, expr) = match words {
        [bang, rest @ ..]
            if bang == "!"
                && !rest.is_empty()
                && !matches!(rest, [op, _] if op == "=" || op == "!=") =>
        {
            (true, rest)
        }
        _ => (false, words),
    };
    let value = match expr {
        [op, path] if matches!(op.as_str(), "-e" | "-d" | "-f" | "-s") => {
            if !crate::valid_path(path) {
                return Ok(2);
            }
            let entry = lookup(path)?;
            match op.as_str() {
                "-e" => entry != Entry::Missing,
                "-d" => entry == Entry::Directory,
                "-f" => matches!(entry, Entry::File(_)),
                _ => matches!(entry, Entry::File(size) if size > 0),
            }
        }
        _ => match predicate(expr) {
            Some(value) => value,
            None => return Ok(2),
        },
    };
    Ok(i32::from(value == negate))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metadata_truth_table_and_negation() {
        for (entry, expected) in [
            (Entry::Missing, [1, 1, 1, 1]),
            (Entry::Directory, [0, 0, 1, 1]),
            (Entry::File(0), [0, 1, 0, 1]),
            (Entry::File(7), [0, 1, 0, 0]),
        ] {
            for (op, code) in ["-e", "-d", "-f", "-s"].into_iter().zip(expected) {
                for bracket in [false, true] {
                    let mut args = vec![op.to_owned(), "../note".to_owned()];
                    if bracket {
                        args.push("]".into());
                    }
                    assert_eq!(
                        evaluate(&args, bracket, |p| {
                            assert_eq!(p, "../note");
                            Ok(entry)
                        }),
                        Ok(code)
                    );
                    args.insert(0, "!".into());
                    assert_eq!(evaluate(&args, bracket, |_| Ok(entry)), Ok(1 - code));
                    for error in [QueryError::NoHandle, QueryError::Failed] {
                        assert_eq!(evaluate(&args, bracket, |_| Err(error)), Err(error));
                    }
                }
            }
        }
    }

    #[test]
    fn reject_before_lookup() {
        for path in ["", "a//b", "bad name", "a/", "a\0b"] {
            assert_eq!(
                evaluate(&["!".into(), "-e".into(), path.into()], false, |_| panic!()),
                Ok(2)
            );
        }
        assert_eq!(
            evaluate(&["-f".into(), "file".into()], true, |_| panic!()),
            Ok(2)
        );
        assert_eq!(
            evaluate(&["-f".into(), "=".into(), "-f".into()], false, |_| panic!()),
            Ok(0)
        );
        assert_eq!(evaluate(&["-e".into()], false, |_| panic!()), Ok(0));
    }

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
