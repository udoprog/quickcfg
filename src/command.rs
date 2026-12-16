//! Helper to run external commands.

use crate::error::{Exit, Message, Result};
use because::Context as _;
use fanfare::Scope;
use std::ffi::{OsStr, OsString};
use std::io;
use std::path::{Path, PathBuf};
use std::process;

/// The decoded output after running a command.
pub struct Output {
    pub status: process::ExitStatus,
    pub stdout: String,
    pub stderr: String,
}

impl Output {
    fn into_exit(self) -> Exit {
        Exit {
            status: self.status,
            stdout: self.stdout,
            stderr: self.stderr,
        }
    }
}

/// A command wrapper that simplifies interaction with external commands.
#[derive(Debug, Clone)]
pub struct Command {
    pub(crate) name: PathBuf,
    pub(crate) working_directory: Option<PathBuf>,
    pub(crate) args: Vec<OsString>,
}

impl Command {
    /// Construct a new command wrapper.
    pub fn new(name: impl Into<PathBuf>) -> Command {
        Command {
            name: name.into(),
            working_directory: None,
            args: Vec::new(),
        }
    }

    /// Push an argument to the command.
    pub fn arg<A>(&mut self, arg: A)
    where
        A: AsRef<OsStr>,
    {
        self.args.push(arg.as_ref().to_owned());
    }

    /// Push a collection of arguments to the command.
    pub fn args<I>(&mut self, args: I)
    where
        I: IntoIterator,
        I::Item: AsRef<OsStr>,
    {
        self.args
            .extend(args.into_iter().map(|arg| arg.as_ref().to_owned()));
    }

    fn command(&self) -> process::Command {
        let mut cmd = process::Command::new(self.name.as_os_str());
        cmd.args(&self.args);

        if let Some(working_directory) = self.working_directory.as_ref() {
            cmd.current_dir(working_directory);
        }

        cmd
    }

    /// The command line, for messages.
    fn display(&self) -> String {
        let mut out = self.name.display().to_string();

        for arg in &self.args {
            out.push(' ');
            out.push_str(&arg.to_string_lossy());
        }

        out
    }

    /// Configure the working directory of this command.
    pub fn working_directory(&mut self, path: impl AsRef<Path>) {
        self.working_directory = Some(path.as_ref().to_owned());
    }

    /// Run the given command, return all lines printed to stdout on success.
    pub fn run_lines(self) -> Result<Vec<String>> {
        let lines = self
            .run_stdout()?
            .split('\n')
            .map(|s| s.to_string())
            .collect();

        Ok(lines)
    }

    /// Run the given command, return a string of all output.
    pub fn run_stdout(self) -> Result<String> {
        Ok(self.run_success()?.stdout)
    }

    /// Run the given command, only checking for status code and providing diagnostics.
    pub fn run_checked(self) -> Result<()> {
        self.run_success()?;
        Ok(())
    }

    /// Test whether the command runs and succeeds, `false` if it is not installed.
    pub fn test(self) -> Result<bool> {
        let display = self.display();

        match self.run() {
            Ok(output) => Ok(output.status.success()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e).context(Message::Running(display)),
        }
    }

    /// Run the given command, whether or not it succeeds.
    pub(crate) fn run_output(self) -> Result<Output> {
        let display = self.display();
        self.run().with_context(|| Message::Running(display))
    }

    /// Run the given command, failing with what it printed unless it succeeds.
    fn run_success(self) -> Result<Output> {
        let display = self.display();
        let output = self.run_output()?;

        if !output.status.success() {
            return Err::<_, Exit>(output.into_exit()).context(Message::Running(display));
        }

        Ok(output)
    }

    /// Run the given command with its output captured, shown with `scope`.
    ///
    /// What it printed is passed on to `scope`, which shows it if it fails.
    pub fn run_checked_in(self, scope: &Scope) -> Result<()> {
        let display = self.display();
        let process = scope.program(&self.name, &self.args).start();

        let output = self
            .command()
            .output()
            .with_context(|| Message::Running(display.clone()))?;

        process.output(&output.stdout);
        process.output(&output.stderr);
        process.end(exit(output.status));
        success(output.status).with_context(|| Message::Running(display))
    }

    /// Run the given command, shown with `scope`, with the terminal left to
    /// it so that it can prompt.
    pub fn run_inherited(&self, scope: &Scope) -> Result<()> {
        let status = self
            .status_in(scope)
            .with_context(|| Message::Running(self.display()))?;

        success(status).with_context(|| Message::Running(self.display()))
    }

    /// Run the given command, shown with `scope`, with the terminal left to it
    /// and whether or not it succeeds.
    pub fn status_in(&self, scope: &Scope) -> io::Result<process::ExitStatus> {
        let process = scope.program(&self.name, &self.args).start();

        let status = {
            let _terminal = scope.interactive();
            self.command().status()?
        };

        process.end(exit(status));
        Ok(status)
    }

    /// Run the given command, return a string of all output.
    pub fn run(self) -> io::Result<Output> {
        let output = self.command().output()?;

        let output = Output {
            status: output.status,
            stdout: String::from_utf8(output.stdout)
                .map_err(|_| io::Error::other("Cannot decode stdout as utf-8"))?,
            stderr: String::from_utf8(output.stderr)
                .map_err(|_| io::Error::other("Cannot decode stderr as utf-8"))?,
        };

        Ok(output)
    }

    /// Run as administrator.
    #[cfg(windows)]
    pub fn runas(self) -> io::Result<i32> {
        crate::ffi::win::shellapi::runas(self)
    }
}

/// Fail with how a command exited unless it succeeded.
///
/// What it printed is not part of the error, since it was passed on as the
/// output of its program.
fn success(status: process::ExitStatus) -> std::result::Result<(), Exit> {
    if status.success() {
        return Ok(());
    }

    Err(Exit {
        status,
        stdout: String::new(),
        stderr: String::new(),
    })
}

fn exit(status: process::ExitStatus) -> fanfare::Exit {
    if let Some(code) = status.code() {
        return fanfare::Exit::Code(code);
    }

    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt as _;

        if let Some(signal) = status.signal() {
            return fanfare::Exit::Signal(signal);
        }
    }

    fanfare::Exit::Unknown
}

#[cfg(test)]
mod tests {
    use super::Command;
    use fanfare::{Exit, testing};

    #[test]
    fn programs_are_shown_with_their_output() {
        let (result, described) = testing::record(|scope| {
            let mut command = Command::new("git");
            command.arg("quickcfg-missing-subcommand");
            command.run_checked_in(scope)
        });

        let error = result.unwrap_err();
        assert_eq!(
            error.to_string(),
            "running `git quickcfg-missing-subcommand`"
        );

        let programs = described.programs();
        assert_eq!(programs.len(), 1);
        assert_eq!(programs[0].program(), "git");
        assert_eq!(programs[0].args(), ["quickcfg-missing-subcommand"]);
        assert_eq!(programs[0].exit(), Some(Exit::Code(1)));
        assert!(!programs[0].output().is_empty());
    }

    #[test]
    fn missing_program_is_not_installed() {
        let mut command = Command::new("quickcfg-missing-program");
        command.arg("--version");
        assert!(!command.test().unwrap());
    }

    #[test]
    fn missing_program_names_the_command() {
        let mut command = Command::new("quickcfg-missing-program");
        command.args(["list", "--installed"]);
        let error = command.run_checked().unwrap_err();
        assert_eq!(
            error.to_string(),
            "running `quickcfg-missing-program list --installed`"
        );
        assert!(std::error::Error::source(&error).is_some());
    }
}
