//! The command line of a program on Windows.

use std::ffi::OsStr;
use std::io;

/// Join `args` into parameters which Windows programs split into the same
/// arguments again.
///
/// A backslash only escapes in front of a `"`, so only those are doubled: see
/// <https://learn.microsoft.com/en-us/windows/win32/api/shellapi/nf-shellapi-commandlinetoargvw>.
pub(crate) fn encode_params<A>(args: A) -> io::Result<String>
where
    A: IntoIterator,
    A::Item: AsRef<OsStr>,
{
    let mut params = String::new();

    for arg in args {
        let Some(arg) = arg.as_ref().to_str() else {
            return Err(io::Error::other("argument is not valid UTF-8"));
        };

        if !params.is_empty() {
            params.push(' ');
        }

        if !arg.is_empty() && !arg.contains([' ', '\t', '\n', '\x0b', '"']) {
            params.push_str(arg);
            continue;
        }

        params.push('"');

        let mut backslashes = 0usize;

        for c in arg.chars() {
            match c {
                '\\' => backslashes = backslashes.saturating_add(1),
                '"' => {
                    // Those before it were pushed once already.
                    params.extend((0..=backslashes).map(|_| '\\'));
                    backslashes = 0;
                }
                _ => backslashes = 0,
            }

            params.push(c);
        }

        params.extend((0..backslashes).map(|_| '\\'));
        params.push('"');
    }

    Ok(params)
}

#[cfg(test)]
mod tests {
    use super::encode_params;

    #[test]
    fn plain_arguments_are_left_alone() {
        assert_eq!(encode_params(["-y", r"C:\x\"]).unwrap(), r"-y C:\x\");
        assert_eq!(encode_params::<[&str; 0]>([]).unwrap(), "");
    }

    #[test]
    fn empty_arguments_are_quoted() {
        assert_eq!(encode_params(["", "a", ""]).unwrap(), r#""" a """#);
    }

    #[test]
    fn backslashes_are_kept_when_quoted() {
        assert_eq!(
            encode_params([r"C:\Program Files\x"]).unwrap(),
            r#""C:\Program Files\x""#
        );
        assert_eq!(
            encode_params([r"\\server\my share"]).unwrap(),
            r#""\\server\my share""#
        );
    }

    #[test]
    fn backslashes_before_quotes_are_doubled() {
        assert_eq!(
            encode_params([r"C:\Program Files\", "b"]).unwrap(),
            r#""C:\Program Files\\" b"#
        );
        assert_eq!(encode_params([r#"a"b"#]).unwrap(), r#""a\"b""#);
        assert_eq!(encode_params([r#"a\"b"#]).unwrap(), r#""a\\\"b""#);
        assert_eq!(encode_params([r#"a\\"b"#]).unwrap(), r#""a\\\\\"b""#);
    }
}
