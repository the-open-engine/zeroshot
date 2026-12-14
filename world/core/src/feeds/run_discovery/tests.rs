use super::*;
use parking_lot::Mutex;
use serde_json::json;
use std::path::Path;

/// Answers `zeroshot list` and `zeroshot history --help` from canned results.
struct Cli {
    list: Mutex<CmdResult>,
    help: Mutex<CmdResult>,
}

fn done(code: i32, out: &str, err: &str) -> CmdResult {
    CmdResult {
        code,
        out: out.into(),
        err: err.into(),
    }
}

impl Host for Cli {
    fn run(
        &self,
        cmd: &[String],
        _cwd: Option<&Path>,
        _secs: u64,
        _stdin: Option<&str>,
    ) -> CmdResult {
        let canned = match cmd[1].as_str() {
            "list" => &self.list,
            "history" => &self.help,
            other => panic!("discovery ran {other}"),
        };
        canned.lock().clone()
    }
    fn now(&self) -> OffsetDateTime {
        OffsetDateTime::UNIX_EPOCH
    }
}

const HELP: &str = "Options:\n      --after <CURSOR>\n      --definition\n";

#[test]
fn discovery_separates_missing_cli_bad_output_old_cli_and_a_real_empty_list() {
    let cli = Cli {
        list: Mutex::new(done(127, "", "OSError: No such file or directory")),
        help: Mutex::new(done(0, HELP, "")),
    };
    // systemd without zeroshot on PATH used to look like "no active runs".
    assert_eq!(
        discover(&cli, 1).outcome,
        Outcome::Failed(Reason::SpawnFailed)
    );
    *cli.list.lock() = done(127, "", "TimeoutExpired: timed out after 1s");
    assert_eq!(discover(&cli, 1).outcome, Outcome::Failed(Reason::Timeout));
    for unproven in [
        "zeroshot: warning\n",
        "{}",
        r#"{"error":"offline"}"#,
        r#"{"runs":[{}]}"#,
    ] {
        *cli.list.lock() = done(0, unproven, "");
        assert_eq!(
            discover(&cli, 1).outcome,
            Outcome::Failed(Reason::BadOutput),
            "{unproven} is not a valid empty list"
        );
    }

    *cli.list.lock() = done(0, r#"{"runs":[]}"#, "");
    assert_eq!(
        discover(&cli, 1),
        Listing {
            runs: Some(vec![]),
            outcome: Outcome::Ready
        },
        "zero jobs is a verified empty list"
    );

    // zeroshot 17.6.2 lists active runs but cannot export their graphs.
    *cli.list.lock() = done(0, &json!({"runs":[{"runId":"r1"}]}).to_string(), "");
    *cli.help.lock() = done(2, "", "error: unexpected argument '--definition' found");
    let old = discover(&cli, 1);
    assert_eq!(old.outcome, Outcome::Incompatible);
    assert_eq!(old.runs.unwrap().len(), 1, "live runs stay visible");
}
