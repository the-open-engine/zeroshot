use super::items;
use crate::{
    error::{Result, WorldError},
    host::{Host, expand_tilde, home_dir},
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::{
    collections::BTreeSet,
    env, fs,
    path::{Path, PathBuf},
};

pub const DEFAULT_CATEGORY_KEYS: &[&str] = &["category", "kind", "roundKind"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LaneSpec {
    pub name: String,
    pub checkout: PathBuf,
    #[serde(default)]
    pub workspace: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FactorySpec {
    pub name: String,
    pub source: PathBuf,
    pub state_dir: PathBuf,
    pub ledger: PathBuf,
    pub claims_file: PathBuf,
    pub applied_file: PathBuf,
    pub factory_profile: String,
    pub factory_title: String,
    pub work_source: String,
    pub issues_repo: String,
    pub issues_label: String,
    pub priority_labels: Vec<String>,
    pub epic_label: String,
    pub owner_label: String,
    pub base_branch: String,
    pub delivered: BTreeSet<String>,
    pub bad: BTreeSet<String>,
    pub ignore_key: String,
    pub category_keys: Vec<String>,
    pub stall_hours: f64,
    pub stall_min_jobs: usize,
    pub targets: Vec<PathBuf>,
    #[serde(rename = "targetNames")]
    pub target_names_list: Vec<String>,
    pub lanes: Vec<LaneSpec>,
    pub operations_command: Vec<String>,
}

impl FactorySpec {
    pub fn target_names(&self) -> Vec<String> {
        self.target_names_list.clone()
    }
}

fn required<'a>(data: &'a Value, key: &str) -> Result<&'a str> {
    data[key]
        .as_str()
        .ok_or_else(|| WorldError::InvalidInput(format!("missing or invalid {key}")))
}

fn strings(data: &Value, key: &str, defaults: &[&str]) -> Vec<String> {
    data[key]
        .as_array()
        .map(|values| {
            values
                .iter()
                .map(|v| {
                    v.as_str()
                        .map(str::to_owned)
                        .unwrap_or_else(|| v.to_string())
                })
                .collect()
        })
        .unwrap_or_else(|| defaults.iter().map(|s| s.to_string()).collect())
}

fn number<T: std::str::FromStr>(data: &Value, key: &str, default: T) -> Result<T> {
    let Some(v) = data.get(key) else {
        return Ok(default);
    };
    let raw = match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    };
    raw.trim()
        .parse()
        .map_err(|_| WorldError::InvalidInput(format!("invalid {key}")))
}

fn lane(data: &Value) -> Result<LaneSpec> {
    Ok(LaneSpec {
        name: required(data, "name")?.into(),
        checkout: expand_tilde(required(data, "checkout")?),
        workspace: data["workspace"].as_bool().unwrap_or(false),
    })
}

pub fn spec_from_json(data: &Value) -> Result<FactorySpec> {
    let field = |key: &str, fallback: &str| data[key].as_str().unwrap_or(fallback).to_owned();
    let path = |key| required(data, key).map(expand_tilde);
    Ok(FactorySpec {
        name: required(data, "name")?.into(),
        source: path("source")?,
        state_dir: path("stateDir")?,
        ledger: path("ledger")?,
        claims_file: path("claimsFile")?,
        applied_file: path("appliedFile")?,
        factory_profile: field("factoryProfile", ""),
        factory_title: field("factoryTitle", ""),
        work_source: field("workSource", "continuous"),
        issues_repo: field("issuesRepo", ""),
        issues_label: field("issuesLabel", "factory-ready"),
        priority_labels: strings(data, "priorityLabels", &["p0", "p1"]),
        epic_label: field("epicLabel", "epic"),
        owner_label: field("ownerLabel", "needs-owner"),
        base_branch: field("baseBranch", "main"),
        delivered: strings(data, "delivered", &["shipped"])
            .into_iter()
            .collect(),
        bad: strings(data, "bad", &["blocked", "failed"])
            .into_iter()
            .collect(),
        ignore_key: field("ignoreKey", ""),
        category_keys: strings(data, "categoryKeys", DEFAULT_CATEGORY_KEYS),
        stall_hours: number(data, "stallHours", 4.0)?,
        stall_min_jobs: number(data, "stallMinJobs", 5)?,
        targets: strings(data, "targets", &[])
            .iter()
            .map(|s| expand_tilde(s))
            .collect(),
        target_names_list: strings(data, "targetNames", &[]),
        lanes: items(&data["lanes"])
            .iter()
            .map(lane)
            .collect::<Result<_>>()?,
        operations_command: strings(data, "operationsCommand", &[]),
    })
}

fn executable(path: &Path) -> bool {
    let Ok(meta) = path.metadata() else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.is_file() && meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    meta.is_file()
}

pub(crate) fn which(name: &str, path: &std::ffi::OsStr) -> Option<PathBuf> {
    env::split_paths(path)
        .map(|dir| dir.join(name))
        .find(|p| executable(p))
}

pub fn find_binary() -> Option<PathBuf> {
    if let Some(path) = env::var_os("ZEROSHOT_DARK_FACTORY_BIN").filter(|p| !p.is_empty()) {
        return Some(path.into());
    }
    let path = env::var_os("PATH").unwrap_or_default();
    ["zeroshot-dark-factory", "zeroshot-factory"]
        .iter()
        .find_map(|name| which(name, &path))
        .or_else(|| {
            [
                ".local/bin/zeroshot-dark-factory",
                ".local/share/zeroshot-dark-factory/venv/bin/zeroshot-dark-factory",
                ".local/share/zeroshot-factory/venv/bin/zeroshot-dark-factory",
            ]
            .iter()
            .map(|p| home_dir().join(p))
            .find(|p| executable(p))
        })
}

fn invoke(args: Vec<String>, host: &dyn Host, timeout: u64) -> Result<Value> {
    let binary = find_binary()
        .ok_or_else(|| WorldError::External("zeroshot-dark-factory CLI not found".into()))?;
    let command: Vec<_> = std::iter::once(binary.to_string_lossy().into_owned())
        .chain(args)
        .collect();
    let done = host.run(&command, None, timeout, None);
    if !done.ok() {
        return Err(WorldError::External(format!(
            "zeroshot-dark-factory {} failed (rc={}): {}",
            command[1],
            done.code,
            done.text().chars().take(300).collect::<String>()
        )));
    }
    Ok(serde_json::from_str(&done.out)?)
}

pub fn snapshot_factories(
    paths: &[String],
    host: &dyn Host,
    runs_file: Option<&Path>,
) -> Result<Value> {
    if paths.is_empty() {
        return Ok(json!({"version":1,"at":null,"runs":null,"factories":[]}));
    }
    let mut args = vec!["snapshot".into()];
    if let Some(path) = runs_file {
        args.extend(["--runs-file".into(), path.to_string_lossy().into_owned()]);
    }
    args.extend_from_slice(paths);
    let data = invoke(args, host, 90)?;
    if data["version"] != 1 {
        return Err(WorldError::External(
            "unsupported zeroshot-dark-factory snapshot schema version".into(),
        ));
    }
    Ok(data)
}

pub fn read_jsonl(path: &Path) -> Vec<Map<String, Value>> {
    fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

pub fn category(row: &Map<String, Value>, config: Option<&FactorySpec>) -> Option<String> {
    let get = |key: &str| {
        row.get(key)?
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    match config {
        Some(c) => c.category_keys.iter().find_map(|k| get(k)),
        None => DEFAULT_CATEGORY_KEYS.iter().find_map(|k| get(k)),
    }
}

pub(super) fn runs(feed: &Value) -> impl Iterator<Item = &Value> {
    items(&feed["workflows"])
        .iter()
        .flat_map(|w| items(&w["jobs"]))
        .flat_map(|j| items(&j["runs"]))
}

pub fn claimed_operation_ids(reports: &[Value]) -> BTreeSet<String> {
    reports
        .iter()
        .flat_map(|r| runs(&r["operations"]))
        .filter_map(|r| r["id"].as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}
