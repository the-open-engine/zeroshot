#![allow(clippy::unwrap_used)] // Adapter fixture outside the test body.
use super::*;
use crate::host::CmdResult;
use std::{path::Path, sync::Mutex};
use time::OffsetDateTime;

struct AdapterHost(Mutex<Vec<Vec<String>>>);
impl Host for AdapterHost {
    fn now(&self) -> OffsetDateTime {
        OffsetDateTime::UNIX_EPOCH
    }
    fn run(
        &self,
        command: &[String],
        _: Option<&Path>,
        timeout: u64,
        _: Option<&str>,
    ) -> CmdResult {
        assert_eq!(timeout, 90);
        self.0.lock().unwrap().push(command.to_vec());
        CmdResult { code: 0, out: r#"{"version":1,"executable":"untrusted","includeAgents":true,"agents":[{"id":"a","title":"Adapter session"}]}"#.into(), err: String::new() }
    }
}

#[test]
fn agent_adapter_is_one_explicit_local_executable_and_payload_cannot_execute_or_discover() {
    let source = AgentFeedSource::parse("./local adapter").unwrap();
    let host = AdapterHost(Mutex::default());
    let payload = source.snapshot_with(&host).unwrap();
    assert_eq!(payload.agents.len(), 1);
    assert_eq!(
        *host.0.lock().unwrap(),
        vec![vec!["./local adapter".to_owned()]]
    );
    assert!(AgentFeedSource::parse(" ").is_err());
    assert!(
        AgentFeedSource::parse("example.JSON")
            .unwrap()
            .cache_key()
            .starts_with("file:")
    );
}

#[test]
fn agent_feed_schema_requires_two_endpoints_per_span() {
    let schema = schemars::generate::SchemaSettings::draft07()
        .for_serialize()
        .into_generator()
        .into_root_schema_for::<AgentFeedPayload>();
    let span = schema
        .pointer("/definitions/AgentFeedSession/properties/spans/items")
        .unwrap();
    assert_eq!(span["minItems"], 2);
    assert_eq!(span["maxItems"], 2);
}
