//! Explicit routing for zeroshot reads. Local has no CLI flag, named targets do.
use crate::host::{CmdResult, Host};
use std::path::Path;
use time::OffsetDateTime;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum RunTarget {
    #[default]
    Local,
    Named(String),
}

impl RunTarget {
    pub(crate) fn on<'a>(&'a self, host: &'a dyn Host) -> TargetHost<'a> {
        TargetHost { target: self, host }
    }
}

/// Decorates reads without moving subprocess execution out of host.rs.
pub(crate) struct TargetHost<'a> {
    target: &'a RunTarget,
    host: &'a dyn Host,
}

impl TargetHost<'_> {
    fn command(&self, command: &[String]) -> Vec<String> {
        let mut command = command.to_vec();
        if command.first().is_some_and(|c| c == "zeroshot")
            && let RunTarget::Named(name) = self.target
        {
            command.extend(["--target".into(), name.clone()]);
        }
        command
    }
}

impl Host for TargetHost<'_> {
    fn now(&self) -> OffsetDateTime {
        self.host.now()
    }

    fn run(
        &self,
        command: &[String],
        cwd: Option<&Path>,
        timeout: u64,
        stdin: Option<&str>,
    ) -> CmdResult {
        self.host.run(&self.command(command), cwd, timeout, stdin)
    }

    fn stream_lines(&self, command: &[String], timeout: u64, group: bool) -> Vec<String> {
        self.host
            .stream_lines(&self.command(command), timeout, group)
    }

    fn stream_result(&self, command: &[String], timeout: u64, group: bool) -> CmdResult {
        self.host
            .stream_result(&self.command(command), timeout, group)
    }
}
