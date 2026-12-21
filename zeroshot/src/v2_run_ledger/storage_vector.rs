//! Storage-only continuation fields. Public v5 vector encoders never accept or emit these.
use openengine_cluster_protocol::{Cursor, RunId, RunVector, RunVectorContent};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

pub(super) fn serialize<S: Serializer>(
    vector: &RunVector,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    let mut value = serde_json::to_value(vector).map_err(serde::ser::Error::custom)?;
    if let RunVectorContent::Continuation {
        resumed_from,
        history_through,
        ..
    } = &vector.content
    {
        value["resumedFrom"] =
            serde_json::to_value(resumed_from).map_err(serde::ser::Error::custom)?;
        if let Some(cursor) = history_through {
            value["historyThrough"] =
                serde_json::to_value(cursor).map_err(serde::ser::Error::custom)?;
        }
    }
    value.serialize(serializer)
}

pub(super) fn deserialize<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<RunVector, D::Error> {
    let mut value = serde_json::Value::deserialize(deserializer)?;
    let continuation =
        value.get("kind").and_then(serde_json::Value::as_str) == Some("continuation");
    let origin = if continuation {
        let fields = value
            .as_object_mut()
            .ok_or_else(|| serde::de::Error::custom("invalid stored vector"))?;
        let run = fields
            .remove("resumedFrom")
            .ok_or_else(|| serde::de::Error::custom("missing stored continuation origin"))?;
        let run: RunId = serde_json::from_value(run).map_err(serde::de::Error::custom)?;
        let cursor: Option<Cursor> = fields
            .remove("historyThrough")
            .map(serde_json::from_value)
            .transpose()
            .map_err(serde::de::Error::custom)?;
        Some((run, cursor))
    } else {
        None
    };
    let mut vector: RunVector = serde_json::from_value(value).map_err(serde::de::Error::custom)?;
    if let (
        Some((run, cursor)),
        RunVectorContent::Continuation {
            resumed_from,
            history_through,
            ..
        },
    ) = (origin, &mut vector.content)
    {
        *resumed_from = run;
        *history_through = cursor;
    }
    Ok(vector)
}
