use crate::Config;
use crate::error::Result;
use crate::git::{Divergence, Git, Upstream};
use crate::http::{Http, Response};
use fanfare::Scope;
use fanfare::testing::{Described, DescribedResult};
use reqwest::{StatusCode, Url};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// `path`, written with `/`, with the separator of this platform, the way `qc`
/// builds paths from its parts.
pub(crate) fn native(path: &str) -> PathBuf {
    Path::new(path).components().collect()
}

/// A configuration without any systems.
pub(crate) fn empty_config() -> Config {
    Config::parse("hierarchy = []\nsystems = []\n").unwrap()
}

/// The lines of every list which was printed, each ending in a newline, and
/// then a `warning:` line for each warning.
///
/// A diff is a `diff <path>` line followed by every line it had, each after a
/// `-`, and every line it has, each after a `+`. That is not how fanfare shows
/// it, which tests should not depend on, but says what it was given in order.
pub(crate) fn printed(described: &Described) -> String {
    let mut out = String::new();

    for result in described.results() {
        match result {
            DescribedResult::List(list) => {
                for item in list.items() {
                    out.push_str(item);
                    out.push('\n');
                }
            }
            DescribedResult::Diff(diff) => {
                out.push_str("diff ");
                out.push_str(diff.path());
                out.push('\n');

                for (sign, text) in [('-', diff.old_text()), ('+', diff.new_text())] {
                    for line in text.unwrap_or_default().lines() {
                        out.push(sign);
                        out.push_str(line);
                        out.push('\n');
                    }
                }
            }
            _ => {}
        }
    }

    for warning in described.warnings() {
        out.push_str("warning: ");
        out.push_str(warning.message());
        out.push('\n');
    }

    out
}

/// A repository which records what is committed.
#[derive(Debug, Default)]
pub(crate) struct FakeGit {
    pub(crate) changes: Mutex<Vec<String>>,
    /// The paths and message of each commit.
    pub(crate) commits: Mutex<Vec<(Vec<String>, String)>>,
}

impl Git for FakeGit {
    fn path(&self) -> &Path {
        Path::new("cfg")
    }

    fn needs_update(&self, _: &Scope) -> Result<bool> {
        unimplemented!()
    }

    fn is_fresh(&self) -> Result<bool> {
        unimplemented!()
    }

    fn force_update(&self) -> Result<()> {
        unimplemented!()
    }

    fn update(&self, _: &Scope) -> Result<bool> {
        unimplemented!()
    }

    fn changes(&self) -> Result<Vec<String>> {
        Ok(self.changes.lock().unwrap().clone())
    }

    fn commit(&self, paths: &[&str], message: &str) -> Result<()> {
        let paths = paths.iter().map(|path| path.to_string()).collect();
        self.commits
            .lock()
            .unwrap()
            .push((paths, message.to_owned()));
        Ok(())
    }

    fn fetch_upstream(&self) -> Result<Upstream> {
        unimplemented!()
    }

    fn divergence(&self) -> Result<Divergence> {
        unimplemented!()
    }
}

/// Responds to every request with the same status and body.
#[derive(Debug, Default)]
pub(crate) struct FakeHttp {
    pub(crate) status: StatusCode,
    pub(crate) body: &'static str,
    /// Whether the connection is cut after the body.
    pub(crate) cut: bool,
}

impl Http for FakeHttp {
    fn get(&self, _: &Url) -> Result<Response> {
        let body = self.body.as_bytes();

        Ok(Response {
            status: self.status,
            body: if self.cut {
                Box::new(body.chain(Cut))
            } else {
                Box::new(body)
            },
        })
    }
}

/// The end of a body whose connection was cut.
struct Cut;

impl Read for Cut {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        Err(io::Error::other("connection cut"))
    }
}
