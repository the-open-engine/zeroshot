//! Supplemental diagnostics only: typed decoding remains the acceptance authority.
use std::{fmt, path::Path};

use schemars::JsonSchema;
use serde::Serialize;
use serde_json::{Value, json};

use super::NativeV2CliError;

const MAX_ERRORS: usize = 256;
const MAX_VISITS: usize = 100_000;
const MAX_DIAGNOSTIC_BYTES: usize = 64 * 1024;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DefinitionIssue {
    pub(super) file_kind: &'static str,
    pub(super) file_path: std::path::PathBuf,
    pub(super) path: Vec<Value>,
    pub(super) node: Option<String>,
    pub(super) message: String,
    pub(super) line: usize,
    pub(super) column: usize,
}

#[derive(Debug, Default)]
pub struct DefinitionErrors {
    pub(super) issues: Vec<DefinitionIssue>,
    pub(super) truncated: bool,
    pub(super) unknown_field: bool,
    bytes: usize,
}

impl DefinitionErrors {
    fn push(&mut self, mut issue: DefinitionIssue) {
        let bytes = serde_json::to_vec(&issue).map_or(MAX_DIAGNOSTIC_BYTES, |bytes| bytes.len());
        if self.issues.len() >= MAX_ERRORS || self.bytes + bytes > MAX_DIAGNOSTIC_BYTES {
            self.truncated = true;
            if self.issues.is_empty() {
                issue.path.clear();
                issue.node = None;
                issue.message = "file diagnostic exceeds the diagnostic byte limit".into();
                self.bytes = serde_json::to_vec(&issue).map_or(0, |bytes| bytes.len());
                self.issues.push(issue);
            }
        } else {
            self.bytes += bytes;
            self.issues.push(issue);
        }
    }
}

impl fmt::Display for DefinitionErrors {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (index, issue) in self.issues.iter().enumerate() {
            if index > 0 {
                writeln!(f)?;
            }
            write!(
                f,
                "{} file {} at {}",
                issue.file_kind,
                issue.file_path.display(),
                pointer(&issue.path)
            )?;
            if let Some(node) = &issue.node {
                write!(f, " (node {node})")?;
            }
            write!(f, ": {}", issue.message)?;
            if issue.line > 0 {
                write!(f, " at line {} column {}", issue.line, issue.column)?;
            }
        }
        if self.truncated {
            write!(
                f,
                "\nadditional file diagnostics omitted (diagnostic limit reached)"
            )?;
        }
        Ok(())
    }
}

impl std::error::Error for DefinitionErrors {}

pub(super) fn pointer(path: &[Value]) -> String {
    if path.is_empty() {
        return "/".into();
    }
    path.iter()
        .map(|part| {
            let part = part
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| part.to_string());
            format!("/{}", part.replace('~', "~0").replace('/', "~1"))
        })
        .collect()
}

pub(super) fn read<T: serde::de::DeserializeOwned + JsonSchema>(
    kind: &'static str,
    path: &Path,
) -> Result<T, NativeV2CliError> {
    let bytes = std::fs::read(path).map_err(|source| NativeV2CliError::Read {
        kind,
        path: path.to_owned(),
        source,
    })?;
    let source = match openengine_cluster_protocol::bounded_json_from_slice::<T>(&bytes) {
        Ok(value) => return Ok(value),
        Err(source) => source,
    };
    // Typed decoding may stop before a later syntax error. Never publish its data error
    // if the complete document cannot be parsed; that error can contain rejected values.
    let value = openengine_cluster_protocol::bounded_json_from_slice::<Value>(&bytes);
    let source = value.as_ref().err().unwrap_or(&source);
    let mut errors = DefinitionErrors {
        unknown_field: source.to_string().starts_with("unknown field "),
        ..DefinitionErrors::default()
    };
    let base = DefinitionIssue {
        file_kind: kind,
        file_path: path.to_owned(),
        path: Vec::new(),
        node: None,
        message: "invalid value or type".into(),
        // Value traversal can reorder fields and find a different typed failure.
        line: 0,
        column: 0,
    };
    if let Ok(value) = &value {
        let schema = schemars::schema_for!(T).to_value();
        let mut collector = Collector {
            root: &schema,
            base,
            errors: &mut errors,
            visits: 0,
            typed: false,
        };
        collector.walk(&schema, value, &mut Vec::new());
        if collector.errors.issues.is_empty() && !collector.errors.truncated {
            // Internally tagged enums buffer their contents and truncate serde's path.
            // Selected schema branches can still locate known field/type constraints.
            collector.typed = true;
            collector.visits = 0;
            collector.walk(&schema, value, &mut Vec::new());
        }
        if collector.errors.issues.is_empty() {
            // Do not echo rejected scalar values. Keep the original classification.
            if let Err(error) = serde_path_to_error::deserialize::<_, T>(value) {
                collector.base.path = error
                    .path()
                    .iter()
                    .filter_map(|segment| match segment {
                        serde_path_to_error::Segment::Seq { index } => Some(json!(index)),
                        serde_path_to_error::Segment::Map { key } => Some(json!(key)),
                        _ => None,
                    })
                    .collect();
            }
            // An object/array path can be only an enum buffering boundary. Do not
            // attribute an otherwise unlocated failure to that ancestor node.
            collector.base.node = value
                .pointer(&pointer(&collector.base.path))
                .filter(|value| !value.is_object() && !value.is_array())
                .and_then(|_| node_at(value, &collector.base.path));
            collector.base.message = if collector.errors.unknown_field {
                "unknown field".into()
            } else {
                "invalid value or type".into()
            };
            collector.errors.push(collector.base);
        }
    } else {
        let mut base = base;
        base.line = source.line();
        base.column = source.column();
        base.message = source
            .to_string()
            .trim_end_matches(&format!(
                " at line {} column {}",
                source.line(),
                source.column()
            ))
            .to_owned();
        errors.push(base);
    }
    Err(NativeV2CliError::Definition(errors))
}

/// Both files are independent even when a uniform runtime later needs the graph to expand.
pub(super) fn pair<A, B>(
    left: Result<A, NativeV2CliError>,
    right: Result<B, NativeV2CliError>,
) -> Result<(A, B), NativeV2CliError> {
    match (left, right) {
        (Ok(left), Ok(right)) => Ok((left, right)),
        (Err(NativeV2CliError::Definition(mut left)), Err(NativeV2CliError::Definition(right))) => {
            for issue in right.issues {
                left.push(issue);
            }
            left.truncated |= right.truncated;
            Err(NativeV2CliError::Definition(left))
        }
        (Err(error), _) | (_, Err(error)) => Err(error),
    }
}

struct Collector<'a> {
    root: &'a Value,
    base: DefinitionIssue,
    errors: &'a mut DefinitionErrors,
    visits: usize,
    typed: bool,
}

impl Collector<'_> {
    fn walk(&mut self, schema: &Value, value: &Value, path: &mut Vec<Value>) {
        self.visits += 1;
        if self.visits > MAX_VISITS {
            self.errors.truncated = true;
            return;
        }
        let schema = resolve(self.root, schema);
        let previous_node = self.base.node.clone();
        if node_schema(schema) {
            self.base.node = value
                .get("name")
                .and_then(Value::as_str)
                .and_then(|name| openengine_cluster_protocol::NodeName::new(name).ok())
                .map(|name| name.to_string());
        } else if path.len() == 2 && path[0] == "nodes" {
            self.base.node = path[1]
                .as_str()
                .and_then(|name| openengine_cluster_protocol::NodeName::new(name).ok())
                .map(|name| name.to_string());
        }
        if self.typed {
            if let Some(message) = value_error(schema, value) {
                self.issue(path, message);
            }
        } else if let Some(required) = schema["required"].as_array() {
            self.required(required, value, path);
        }
        for keyword in ["oneOf", "anyOf"] {
            if let Some(branches) = schema[keyword].as_array() {
                let selected: Vec<_> = branches
                    .iter()
                    .filter(|branch| self.matches_branch(branch, value, true))
                    .collect();
                if selected.len() == 1 {
                    self.walk(selected[0], value, path);
                } else {
                    // Without a discriminator only requirements shared by every variant are known.
                    let common: Vec<_> = branches
                        .first()
                        .and_then(|branch| resolve(self.root, branch)["required"].as_array())
                        .into_iter()
                        .flatten()
                        .filter(|field| {
                            branches.iter().all(|branch| {
                                resolve(self.root, branch)["required"]
                                    .as_array()
                                    .is_some_and(|required| required.contains(field))
                            })
                        })
                        .cloned()
                        .collect();
                    self.required(&common, value, path);
                }
            }
        }
        if let Some(branches) = schema["allOf"].as_array() {
            for branch in branches {
                if self.errors.truncated {
                    break;
                }
                self.walk(branch, value, path);
            }
        }
        if let Some(object) = value.as_object() {
            for (key, child) in object {
                if self.errors.truncated {
                    break;
                }
                let property = schema["properties"]
                    .get(key)
                    .or_else(|| schema.get("additionalProperties").filter(|s| s.is_object()))
                    // Canonical identifier maps use one pattern with one value schema.
                    // Key validity remains the typed decoder's responsibility.
                    .or_else(|| {
                        schema["patternProperties"]
                            .as_object()
                            .filter(|patterns| patterns.len() == 1)
                            .and_then(|patterns| patterns.values().next())
                    });
                if let Some(property) = property {
                    path.push(json!(key));
                    self.walk(property, child, path);
                    path.pop();
                } else if self.typed && schema["additionalProperties"] == false {
                    path.push(json!(key));
                    self.issue(path, format!("unknown field {}", json!(key)));
                    path.pop();
                }
            }
        }
        if let (Some(items), Some(item_schema)) = (value.as_array(), schema.get("items")) {
            for (index, child) in items.iter().enumerate() {
                if self.errors.truncated {
                    break;
                }
                path.push(json!(index));
                self.walk(item_schema, child, path);
                path.pop();
            }
        }
        self.base.node = previous_node;
    }

    fn matches_branch(&mut self, schema: &Value, value: &Value, check_tag: bool) -> bool {
        self.visits += 1;
        if self.visits > MAX_VISITS {
            self.errors.truncated = true;
            return false;
        }
        let schema = resolve(self.root, schema);
        if check_tag && let Some(properties) = schema["properties"].as_object() {
            let tags: Vec<_> = properties
                .iter()
                .filter_map(|(key, schema)| schema.get("const").map(|tag| (key, tag)))
                .collect();
            if tags.iter().any(|(key, _)| value.get(*key).is_some()) {
                return tags.iter().all(|(key, tag)| value.get(*key) == Some(*tag));
            }
        }
        // Nullable references can wrap a tagged enum rather than expose its type.
        // Match their shape first: invalid inner tags still leave common requirements known.
        for keyword in ["oneOf", "anyOf"] {
            if let Some(branches) = schema[keyword].as_array() {
                return branches
                    .iter()
                    .any(|branch| self.matches_branch(branch, value, false));
            }
        }
        schema["type"]
            .as_str()
            .is_some_and(|kind| matches_type(kind, value))
    }

    fn issue(&mut self, path: &[Value], message: String) {
        self.errors.push(DefinitionIssue {
            file_kind: self.base.file_kind,
            file_path: self.base.file_path.clone(),
            node: self.base.node.clone(),
            path: path.to_vec(),
            message,
            // Schema paths do not locate source bytes; the typed error may be elsewhere.
            line: 0,
            column: 0,
        });
    }

    fn required(&mut self, required: &[Value], value: &Value, path: &[Value]) {
        let Some(object) = value.as_object() else {
            return;
        };
        for field in required
            .iter()
            .filter_map(Value::as_str)
            .filter(|field| !object.contains_key(*field))
        {
            if self.errors.issues.len() >= MAX_ERRORS {
                self.errors.truncated = true;
                return;
            }
            let mut missing = path.to_vec();
            missing.push(json!(field));
            self.errors.push(DefinitionIssue {
                file_kind: self.base.file_kind,
                file_path: self.base.file_path.clone(),
                node: self.base.node.clone(),
                path: missing,
                message: format!("missing field `{field}`"),
                line: 0,
                column: 0,
            });
        }
    }
}

// These supplemental checks locate common typed failures without echoing their values.
// They run only after typed rejection; they are never an acceptance policy.
fn value_error(schema: &Value, value: &Value) -> Option<String> {
    if let Some(expected) = schema.get("type") {
        let matches = |kind: &Value| kind.as_str().is_some_and(|kind| matches_type(kind, value));
        let valid = expected
            .as_array()
            .map_or_else(|| matches(expected), |types| types.iter().any(matches));
        if !valid {
            return Some(format!("expected type {expected}"));
        }
    }
    for (keyword, relation) in [("minimum", "at least"), ("maximum", "at most")] {
        if let (Some(bound), Some(number)) = (schema[keyword].as_f64(), value.as_f64())
            && ((keyword == "minimum" && number < bound)
                || (keyword == "maximum" && number > bound))
        {
            return Some(format!("number must be {relation} {}", schema[keyword]));
        }
    }
    if let Some(variants) = schema["enum"].as_array()
        && !variants.contains(value)
    {
        return Some(format!("expected one of {}", schema["enum"]));
    }
    None
}

fn node_schema(schema: &Value) -> bool {
    let named = |schema: &Value| {
        schema["properties"].get("name").is_some() && schema["properties"].get("kind").is_some()
    };
    named(schema)
        || schema["oneOf"]
            .as_array()
            .is_some_and(|branches| !branches.is_empty() && branches.iter().all(named))
}

fn resolve<'a>(root: &'a Value, schema: &'a Value) -> &'a Value {
    schema["$ref"]
        .as_str()
        .and_then(|reference| reference.strip_prefix('#'))
        .and_then(|pointer| root.pointer(pointer))
        .unwrap_or(schema)
}

fn matches_type(kind: &str, value: &Value) -> bool {
    match kind {
        "object" => value.is_object(),
        "array" => value.is_array(),
        "null" => value.is_null(),
        "string" => value.is_string(),
        "boolean" => value.is_boolean(),
        "integer" => value.as_f64().is_some_and(|number| number.fract() == 0.0),
        "number" => value.is_number(),
        _ => false,
    }
}

fn node_at(value: &Value, path: &[Value]) -> Option<String> {
    let mut current = value;
    let mut node = path
        .get(1)
        .and_then(Value::as_str)
        .filter(|_| path.first() == Some(&json!("nodes")))
        .and_then(|key| openengine_cluster_protocol::NodeName::new(key).ok())
        .map(|name| name.to_string());
    for index in 0..=path.len() {
        if current.get("kind").is_some()
            && let Some(name) = current.get("name").and_then(Value::as_str)
        {
            node = openengine_cluster_protocol::NodeName::new(name)
                .ok()
                .map(|name| name.to_string());
        }
        let Some(part) = path.get(index) else {
            break;
        };
        if let Some(key) = part.as_str() {
            current = &current[key];
        } else if let Some(index) = part.as_u64() {
            current = &current[index as usize];
        }
    }
    node
}
