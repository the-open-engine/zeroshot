use zeroshot_engine::execution::process::{
    ProcessCleanupEvidence, ProcessLaunchEvidence, ProcessRunnerError, ProcessSession,
    ProcessSessionOutput,
};

#[test]
fn process_completion_preserves_external_struct_construction_updates_and_destructuring() {
    // This integration target is a downstream crate: private or additional required fields
    // must not prevent callers from constructing, updating or exhaustively matching output.
    for code in [None, Some(0), Some(17)] {
        let output = ProcessSessionOutput {
            launch_evidence: ProcessLaunchEvidence::MayHaveStarted,
            exit_code: code,
            termination_signal: None,
            core_dumped: false,
            stderr_tail: b"retained stderr".to_vec(),
            stderr_tail_truncated: true,
            cancelled: false,
            timed_out: false,
            cleanup: ProcessCleanupEvidence::Reaped,
            post_launch_error: None,
        };
        let updated = ProcessSessionOutput {
            exit_code: Some(0),
            ..output.clone()
        };
        let ProcessSessionOutput {
            launch_evidence,
            exit_code,
            termination_signal,
            core_dumped,
            stderr_tail,
            stderr_tail_truncated,
            cancelled,
            timed_out,
            cleanup,
            post_launch_error,
        } = updated;
        assert_eq!(exit_code, Some(0));
        assert_eq!(
            ProcessSessionOutput {
                launch_evidence,
                exit_code: code,
                termination_signal,
                core_dumped,
                stderr_tail,
                stderr_tail_truncated,
                cancelled,
                timed_out,
                cleanup,
                post_launch_error,
            },
            output
        );
    }
    // Keep the public completion methods' existing return types as part of the contract.
    async fn public_completion_types(session: &mut ProcessSession) {
        let _: Result<ProcessSessionOutput, ProcessRunnerError> = session.wait().await;
        let _: Result<ProcessSessionOutput, ProcessRunnerError> = session.release().await;
    }
    let _ = public_completion_types;
}
