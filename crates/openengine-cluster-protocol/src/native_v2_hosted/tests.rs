use serde_json::json;

use super::{HostedRunStatus, HostedRunStreamFrame};
use crate::{RunStatus, SubscriptionCloseReason};

#[test]
fn oecp_status_conversion_never_synthesizes_queued() {
    let queued = HostedRunStatus::queued();
    assert!(queued.as_target().is_none());
    for value in [
        json!({"phase":"admitted"}),
        json!({"phase":"running","activeExecutions":[]}),
        json!({"phase":"stopping","activeExecutions":[]}),
        json!({"phase":"running","activeExecutions":[],"graphResult":{"status":"succeeded","output":42}}),
        json!({"phase":"stopping","activeExecutions":[],"graphResult":{"status":"failed","reason":"worker_failed"}}),
        json!({
            "phase":"finished",
            "terminalResult":{"status":"succeeded","output":null},
            "metadata":{}
        }),
    ] {
        let oecp = serde_json::from_value::<RunStatus>(value.clone());
        assert!(oecp.is_ok());
        let Ok(oecp) = oecp else {
            return;
        };
        let hosted = HostedRunStatus::target(oecp);
        assert!(hosted.as_target().is_some());
        assert!(!matches!(hosted, HostedRunStatus::Queued(_)));
        assert_eq!(serde_json::to_value(hosted).expect("hosted status"), value);
    }
}

#[test]
fn closed_stream_frame_has_stable_ndjson_shape() {
    for (reason, wire) in [
        (SubscriptionCloseReason::Done, "done"),
        (SubscriptionCloseReason::HistoryReset, "HISTORY_RESET"),
    ] {
        let frame = HostedRunStreamFrame::<serde_json::Value>::Closed { reason };
        let serialized = serde_json::to_value(frame);
        assert!(
            serialized
                .as_ref()
                .is_ok_and(|value| value == &json!({"type":"closed","reason":wire}))
        );
        let decoded: HostedRunStreamFrame<serde_json::Value> =
            serde_json::from_value(serialized.expect("stream frame must serialize"))
                .expect("stream frame must decode");
        assert_eq!(decoded, HostedRunStreamFrame::Closed { reason });
    }
}
