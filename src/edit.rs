//! Open configuration files in the user's editor.

use anyhow::{Context as _, Result, anyhow, bail};
use std::ffi::OsString;
use std::iter::Peekable;
use std::mem;
use std::path::Path;
use std::str::Chars;

use crate::Command;

/// Variables naming the editor, in order of preference.
const VARIABLES: [&str; 2] = ["VISUAL", "EDITOR"];

/// Open `path` in the editor and return the exit code of the editor.
pub fn run(path: &Path) -> Result<i32> {
    let command = command(|name| std::env::var_os(name), !cfg!(windows), path)?;
    let program = command.name.display().to_string();

    let status = command
        .status()
        .with_context(|| anyhow!("Failed to run editor: {program}"))?;

    status
        .code()
        .with_context(|| anyhow!("Editor `{program}` did not exit normally: {status}"))
}

/// Build the command which edits `path`, looking up variables using `var`.
///
/// Variables which are unset or blank are skipped.
fn command(var: impl Fn(&str) -> Option<OsString>, escapes: bool, path: &Path) -> Result<Command> {
    for name in VARIABLES {
        let Some(value) = var(name) else {
            continue;
        };

        let Some(value) = value.to_str() else {
            bail!("${name} is not valid unicode");
        };

        if value.trim().is_empty() {
            continue;
        }

        let mut words = split(value, escapes)
            .with_context(|| anyhow!("Invalid ${name}: {value}"))?
            .into_iter();

        let Some(program) = words.next().filter(|p| !p.is_empty()) else {
            bail!("Invalid ${name}, no program named: {value}");
        };

        let mut command = Command::new(program);
        command.args(words);
        command.arg(path);
        return Ok(command);
    }

    bail!("Cannot edit: neither $VISUAL nor $EDITOR is set");
}

/// Split a string into words following shell quoting rules, without any
/// expansion.
///
/// Backslash only escapes if `escapes` is set, since it separates paths on
/// Windows.
fn split(input: &str, escapes: bool) -> Result<Vec<String>> {
    let mut words = Vec::new();
    let mut word = String::new();
    // Distinguishes an empty quoted word from no word.
    let mut pending = false;
    let mut it = input.chars().peekable();

    while let Some(c) = it.next() {
        match c {
            ' ' | '\t' | '\n' | '\r' => {
                if mem::take(&mut pending) {
                    words.push(mem::take(&mut word));
                }
            }
            '\'' => {
                pending = true;

                loop {
                    match it.next() {
                        Some('\'') => break,
                        Some(c) => word.push(c),
                        None => bail!("Unterminated single quote"),
                    }
                }
            }
            '"' => {
                pending = true;
                double_quoted(&mut it, escapes, &mut word)?;
            }
            '\\' if escapes => match it.next() {
                // Line continuation.
                Some('\n') => {}
                Some(c) => {
                    pending = true;
                    word.push(c);
                }
                None => bail!("Trailing backslash"),
            },
            c => {
                pending = true;
                word.push(c);
            }
        }
    }

    if pending {
        words.push(word);
    }

    Ok(words)
}

/// Read the remainder of a double quoted string into `word`.
fn double_quoted(it: &mut Peekable<Chars<'_>>, escapes: bool, word: &mut String) -> Result<()> {
    while let Some(c) = it.next() {
        match c {
            '"' => return Ok(()),
            '\\' if escapes => match it.next_if(|c| matches!(c, '"' | '\\' | '$' | '`' | '\n')) {
                Some('\n') => {}
                Some(c) => word.push(c),
                None => word.push('\\'),
            },
            c => word.push(c),
        }
    }

    bail!("Unterminated double quote");
}

#[cfg(test)]
mod tests {
    use super::{command, split};
    use std::ffi::OsString;
    use std::path::Path;

    fn select(vars: &[(&str, &str)]) -> anyhow::Result<Vec<OsString>> {
        let var = |name: &str| {
            vars.iter()
                .find(|(n, _)| *n == name)
                .map(|(_, v)| OsString::from(v))
        };

        let command = command(var, true, Path::new("my config.yml"))?;
        let mut out = vec![command.name.into_os_string()];
        out.extend(command.args);
        Ok(out)
    }

    #[test]
    fn visual_is_preferred() {
        let out = select(&[("EDITOR", "vi"), ("VISUAL", "code -w")]).unwrap();
        assert_eq!(out, ["code", "-w", "my config.yml"]);
    }

    #[test]
    fn editor_is_the_fallback() {
        let out = select(&[("EDITOR", "vi")]).unwrap();
        assert_eq!(out, ["vi", "my config.yml"]);

        let out = select(&[("VISUAL", "  "), ("EDITOR", "vi")]).unwrap();
        assert_eq!(out, ["vi", "my config.yml"]);
    }

    #[test]
    fn missing_editor_names_both_variables() {
        for vars in [&[][..], &[("VISUAL", ""), ("EDITOR", "")][..]] {
            let error = select(vars).unwrap_err().to_string();
            assert!(error.contains("$VISUAL"), "{error}");
            assert!(error.contains("$EDITOR"), "{error}");
        }
    }

    #[test]
    fn invalid_editor_is_an_error() {
        assert!(select(&[("VISUAL", "'vi"), ("EDITOR", "vi")]).is_err());
        assert!(select(&[("EDITOR", "''")]).is_err());
    }

    #[test]
    fn words_are_split_like_a_shell() {
        let cases: &[(&str, &[&str])] = &[
            ("", &[]),
            (" code \t -w\n", &["code", "-w"]),
            ("'/opt/My Editor/bin' -w", &["/opt/My Editor/bin", "-w"]),
            (r#""a b" c"d e"f"#, &["a b", "cd ef"]),
            (r"a\ b \'c", &["a b", "'c"]),
            (r#""a \" \\ \n" '\'"#, &[r#"a " \ \n"#, r"\"]),
            ("a '' \"\"", &["a", "", ""]),
            ("a\\\nb \"c\\\nd\"", &["ab", "cd"]),
            ("$HOME ~ *", &["$HOME", "~", "*"]),
        ];

        for (input, expected) in cases {
            assert_eq!(split(input, true).unwrap(), *expected, "{input:?}");
        }
    }

    #[test]
    fn backslash_is_literal_without_escapes() {
        let words = split(r#"C:\Windows\notepad.exe "C:\a b\""#, false).unwrap();
        assert_eq!(words, [r"C:\Windows\notepad.exe", r"C:\a b\"]);
    }

    #[test]
    fn unterminated_input_is_an_error() {
        for input in ["'a", "\"a", "a\\", r#""a\""#] {
            assert!(split(input, true).is_err(), "{input:?}");
        }
    }
}
