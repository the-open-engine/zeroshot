//! Adapt a complete editable document to the workspace API, which also accepts
//! partial saves from older editors. Never rely on a partial-save default.
use std::fs::File;
use std::io::{Read, stdin};
use std::path::Path;

use serde_json::{Map, Value};
use uuid::Uuid;

use super::{Error, Scope, label, parse_scope};

type Object = Map<String, Value>;
const MAX_BYTES: u64 = 4 * 1024 * 1024;

pub(super) fn read(path: &Path) -> Result<(Scope, Value), Error> {
    let read_error = |source| Error::Read {
        kind: "environment",
        path: path.to_owned(),
        source,
    };
    let input: Box<dyn Read> = if path == Path::new("-") {
        Box::new(stdin())
    } else {
        Box::new(File::open(path).map_err(read_error)?)
    };
    let mut bytes = Vec::new();
    input
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(read_error)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(Error::Usage("environment JSON exceeds 4 MiB".into()));
    }
    parse(&bytes)
}

pub(super) fn parse(bytes: &[u8]) -> Result<(Scope, Value), Error> {
    let mut body: Object = serde_json::from_slice(bytes).map_err(|error| {
        Error::Usage(format!(
            "expected a JSON environment object at line {}, column {}",
            error.line(),
            error.column()
        ))
    })?;
    let scope = body
        .remove("scope")
        .and_then(|s| parse_scope(s.as_str()?).ok())
        .ok_or_else(|| Error::Usage("environment scope must be user or org".into()))?;
    let revision = match (body.remove("id"), body.remove("revision")) {
        (None, None) => Value::Null,
        (Some(id), Some(rev)) if valid_id(&rev) => {
            let id = id
                .as_str()
                .and_then(|s| Uuid::parse_str(s).ok())
                .ok_or_else(|| Error::Usage("expected an environment UUID".into()))?;
            body.insert("id".into(), Value::String(id.to_string()));
            rev
        }
        _ => {
            return Err(Error::Usage(
                "supply both id and revision to replace, or neither to create".into(),
            ));
        }
    };
    if !revision.is_null() {
        require_sections(&body, scope).map_err(|msg| Error::Usage(msg.into()))?;
    }
    normalize(&mut body, scope).map_err(|msg| Error::Usage(msg.into()))?;
    body.insert("expectedRevision".into(), revision);
    body.insert("repositoryFormat".into(), Value::from("typed"));
    Ok((scope, Value::Object(body)))
}

fn normalize(body: &mut Object, scope: Scope) -> Result<(), &'static str> {
    if body.keys().any(|key| {
        !matches!(
            key.as_str(),
            "name"
                | "id"
                | "definition"
                | "repositories"
                | "seeds"
                | "githubAccess"
                | "egress"
                | "privateAccess"
                | "targetId"
                | "targetPool"
                | "scope"
                | "revision"
        )
    }) {
        return Err("unknown environment field. Edit the document from environment show --json");
    }
    let name = body.get("name").and_then(Value::as_str).unwrap_or_default();
    if !name
        .as_bytes()
        .first()
        .is_some_and(u8::is_ascii_alphanumeric)
        || name.len() > 64
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    {
        return Err(
            "use 1–64 letters (A–Z, a–z), digits, dots, underscores or hyphens for the environment name. Start with a letter or digit",
        );
    }
    let definition = body
        .get_mut("definition")
        .and_then(Value::as_object_mut)
        .ok_or("environment definition must be a JSON object")?;
    // Only an explicit null clears an existing machine size at this endpoint.
    definition.entry("size").or_insert(Value::Null);
    // Personal reads include an empty routes list. The write API accepts that field only for orgs.
    if scope == Scope::User
        && let Some(routes) = body.remove("privateAccess")
        && !routes.as_array().is_some_and(Vec::is_empty)
    {
        return Err("privateAccess is only available for org environments");
    }
    if !valid_placement(body) {
        return Err("targetPool requires a targetId. Use runner UUIDs in priority order");
    }
    Ok(())
}

fn valid_text(value: &Value) -> bool {
    value
        .as_str()
        .is_some_and(|s| !s.is_empty() && !s.chars().any(char::is_control))
}

fn valid_id(value: &Value) -> bool {
    value.as_str().is_some_and(|id| Uuid::parse_str(id).is_ok())
}

fn valid_placement(body: &Object) -> bool {
    let primary = body.get("targetId").unwrap_or(&Value::Null);
    let Some(pool) = body.get("targetPool").filter(|value| !value.is_null()) else {
        return primary.is_null() || valid_id(primary);
    };
    valid_id(primary)
        && pool.is_object()
        && pool.get("platformCli").is_none_or(Value::is_boolean)
        && pool
            .get("fallbackTargetIds")
            .is_none_or(|ids| ids.as_array().is_some_and(|ids| ids.iter().all(valid_id)))
        && pool
            .get("hostedFallback")
            .is_none_or(|hosted| hosted.is_null() || valid_text(&hosted["size"]))
}

fn require_sections(body: &Object, scope: Scope) -> Result<(), &'static str> {
    if !body.contains_key("targetId") || !body.contains_key("targetPool") {
        return Err("include targetId and targetPool in a replacement. Use null to clear them");
    }
    if !body.get("repositories").is_some_and(Value::is_array)
        || !body.get("seeds").is_some_and(Value::is_array)
    {
        return Err("include repositories and seeds in a replacement. Use [] to clear them");
    }
    if !body.get("githubAccess").is_some_and(Value::is_object)
        || !body.get("egress").is_some_and(Value::is_object)
    {
        return Err("include githubAccess and egress in a replacement");
    }
    if scope == Scope::Org && !body.get("privateAccess").is_some_and(Value::is_array) {
        return Err("include privateAccess in an org replacement. Use [] to clear it");
    }
    Ok(())
}

pub(super) fn invalid_response() -> Error {
    Error::Target(
        "invalid environment response. Check the saved environment before retrying".into(),
    )
}

fn typed(mut body: Value) -> Result<Value, Error> {
    let object = body.as_object_mut().ok_or_else(invalid_response)?;
    if object
        .remove("repositoryFormat")
        .as_ref()
        .and_then(Value::as_str)
        != Some("typed")
    {
        return Err(Error::Target(
            "target did not confirm complete repository assignments".into(),
        ));
    }
    Ok(body)
}

fn identify(item: &mut Value, scope: Scope) -> Result<&mut Object, Error> {
    if !valid_id(&item["id"]) || !valid_id(&item["revision"]) || !valid_text(&item["name"]) {
        return Err(invalid_response());
    }
    let object = item.as_object_mut().ok_or_else(invalid_response)?;
    object.insert("scope".into(), Value::from(label(scope)));
    object.entry("targetId").or_insert(Value::Null);
    object.entry("targetPool").or_insert(Value::Null);
    if !valid_placement(object) {
        return Err(invalid_response());
    }
    Ok(object)
}

pub(super) fn export(scope: Scope, body: Value, expected: Option<&str>) -> Result<Value, Error> {
    let mut item = typed(body)?;
    let object = identify(&mut item, scope)?;
    if expected.is_some_and(|id| object["id"] != id) {
        return Err(invalid_response());
    }
    require_sections(object, scope).map_err(|_| invalid_response())?;
    normalize(object, scope).map_err(|_| invalid_response())?;
    Ok(item)
}

pub(super) fn list(scope: Scope, body: Value) -> Result<Vec<Value>, Error> {
    let mut body = typed(body)?;
    let rows = body
        .get_mut("environments")
        .and_then(Value::as_array_mut)
        .ok_or_else(invalid_response)?;
    for row in &mut *rows {
        identify(row, scope)?;
    }
    Ok(std::mem::take(rows))
}
