use super::*;

fn forced_completion() -> ProcessSessionOutput {
    let mut process = completion(ProcessCleanupEvidence::Reaped, false);
    #[cfg(unix)]
    {
        process.exit_code = None;
        process.termination_signal = Some(libc::SIGKILL);
    }
    #[cfg(windows)]
    {
        process.exit_code = Some(1);
    }
    process
}

#[test]
fn only_confirmed_release_escalation_after_success_is_neutral() {
    let process = forced_completion();
    assert!(expected_forced_release(
        &Ok(completed_output()),
        &Ok(process.clone()),
        None,
        true
    ));
    for case in [
        "independent-kill",
        "cancelled",
        "deadline",
        "cleanup",
        "io",
        "core",
        "exit",
        "missing-exit",
        "clean-exit",
    ] {
        let mut process = process.clone();
        let forced_on_release = case != "independent-kill";
        match case {
            "independent-kill" => {}
            "cancelled" => process.cancelled = true,
            "deadline" => process.timed_out = true,
            "cleanup" => process.cleanup = ProcessCleanupEvidence::TimedOut,
            "io" => process.post_launch_error = Some("independent I/O error".to_owned()),
            "core" => process.core_dumped = true,
            "exit" => {
                process.exit_code = Some(17);
                process.termination_signal = None;
            }
            "missing-exit" => {
                process.exit_code = None;
                process.termination_signal = None;
            }
            "clean-exit" => {
                process.exit_code = Some(0);
                process.termination_signal = None;
            }
            _ => unreachable!(),
        }
        assert!(
            !expected_forced_release(
                &Ok(completed_output()),
                &Ok(process.clone()),
                None,
                forced_on_release
            ),
            "{case}"
        );
        if !matches!(case, "cancelled" | "clean-exit") {
            assert!(
                cleanup_failure_diagnostic(&Ok(completed_output()), &Ok(process), None, &[])
                    .is_some(),
                "{case}"
            );
        }
    }
    let input = ProcessRunnerError::Io("input failed".to_owned());
    assert!(!expected_forced_release(
        &Ok(completed_output()),
        &Ok(process.clone()),
        Some(&input),
        true
    ));
    for output in [
        Err(NodeRunnerError::DurableOutputClosed),
        Ok(CodexOutput::provider_failure("native error".to_owned())),
        Ok(CodexOutput::parse(b"")),
        retain_delivery_evidence(
            completed_output(),
            Some(NodeRunnerError::DurableOutputClosed),
        ),
    ] {
        assert!(!expected_forced_release(
            &output,
            &Ok(process.clone()),
            None,
            true
        ));
        assert!(
            resolve_process_completion(output, Ok(process.clone()), false)
                .assert_value()
                .failure_message()
                .is_some()
        );
    }
    assert!(!expected_forced_release(
        &Ok(completed_output()),
        &Err(input),
        None,
        true
    ));
}
