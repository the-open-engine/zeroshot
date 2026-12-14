//! Reads a saved snapshot file and checks it is a world snapshot this build can serve read-only.
use crate::{
    error::{Result, WorldError},
    world,
};
use axum::body::Bytes;
use serde_json::{Value, json};
use std::{path::PathBuf, time::SystemTime};

pub(super) fn parse(bytes: &[u8]) -> Result<Bytes> {
    let mut data: Value = serde_json::from_slice(bytes)?;
    if !data.is_object() || !data["factories"].is_array() {
        return Err(WorldError::InvalidInput(
            "Expected a world snapshot with factories".into(),
        ));
    }
    if data
        .get("schemaVersion")
        .is_some_and(|v| v != world::SCHEMA_VERSION)
    {
        return Err(WorldError::InvalidInput(
            "Unsupported world snapshot version".into(),
        ));
    }
    for key in [
        "expeditions",
        "expeditionTimeline",
        "externalAgents",
        "externalAgentTimeline",
        "relations",
    ] {
        if data.get(key).is_some_and(|v| !v.is_array()) {
            return Err(WorldError::InvalidInput(format!(
                "Expected an array for {key}"
            )));
        }
    }
    // Never trust capabilities recorded by a live producer. Preserve every other field and timestamp.
    data["host"] = json!({"localActions": false, "chat": false, "village": false});
    Ok(Bytes::from(data.to_string()))
}

pub(super) async fn read(path: &PathBuf) -> Result<(SystemTime, Bytes)> {
    let modified = tokio::fs::metadata(path).await?.modified()?;
    Ok((modified, parse(&tokio::fs::read(path).await?)?))
}
