//! Global agents contribute run usage and labelled output without creating graph executions.
use super::{AttachReceiveError, DurableNodeEvent, DurableOutput, LiveOutputStream, bounded_log_text};
use crate::v2_run_ledger::{
    RunEvent, RunLedger, RunLedgerError, SafeLogLine, SafeLogStream, MAX_SAFE_LOG_BYTES,
};
use openengine_cluster_protocol::RunId;

pub(crate) async fn record_global_output(
    ledger: &dyn RunLedger,
    run_id: &RunId,
    label: &str,
    mut output: DurableOutput,
) -> Result<(), RunLedgerError> {
    loop {
        let event = match output.recv().await {
            Ok(event) => event,
            Err(AttachReceiveError::Closed) => return Ok(()),
            Err(AttachReceiveError::Lagged) => {
                return Err(RunLedgerError::InvalidEvent("lost global agent output"));
            }
        };
        let event = global_event(label, event)?;
        ledger.append(run_id, vec![event]).await?;
    }
}

fn global_event(label: &str, event: DurableNodeEvent) -> Result<RunEvent, RunLedgerError> {
    Ok(match event {
        DurableNodeEvent::DeliveryState(_) | DurableNodeEvent::DeliveryProgress(_) => {
            return Err(RunLedgerError::InvalidEvent("invalid global agent output"));
        }
        DurableNodeEvent::TokenUsage(usage) => RunEvent::RunTokenUsageObserved { usage },
        DurableNodeEvent::Output { output, timestamp } => RunEvent::SafeLog {
            execution: None,
            timestamp,
            stream: match output.stream {
                LiveOutputStream::Error => SafeLogStream::Error,
                _ => SafeLogStream::System,
            },
            line: SafeLogLine::new(bounded_log_text(
                format!("[{}] {}", label, output.text),
                MAX_SAFE_LOG_BYTES,
            ))
            .map_err(|_| RunLedgerError::InvalidEvent("invalid global agent output"))?,
            // Auxiliary failures do not establish the primary graph's failure context.
            diagnostic: None,
        },
    })
}
