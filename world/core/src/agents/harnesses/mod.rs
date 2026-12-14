//! Embedded tool descriptors with local, field-wise TOML overrides. Loaded once per home.
mod format;
mod location;
mod schema;
pub use format::Format;
use include_dir::{Dir, include_dir};
pub use location::LocatedTranscript;
pub use schema::{Descriptor, Style, Transcript};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::{Arc, LazyLock},
};

static BUILTIN: Dir<'_> = include_dir!("$CARGO_MANIFEST_DIR/src/agents/harnesses/builtin");
static REGISTRIES: LazyLock<parking_lot::Mutex<BTreeMap<PathBuf, Arc<Registry>>>> =
    LazyLock::new(parking_lot::Mutex::default);
static CURRENT: LazyLock<Arc<Registry>> = LazyLock::new(|| for_home(&crate::host::home_dir()));

#[derive(Default)]
pub struct Registry {
    pub tools: Vec<Descriptor>,
    pub errors: Vec<String>,
}

fn merge(base: &mut toml::Value, patch: toml::Value) {
    if let (Some(dst), Some(src)) = (base.as_table_mut(), patch.as_table()) {
        for (key, value) in src {
            match dst.get_mut(key) {
                Some(old) => merge(old, value.clone()),
                None => {
                    dst.insert(key.clone(), value.clone());
                }
            }
        }
    } else {
        *base = patch;
    }
}

fn validate_identity(d: &Descriptor) -> Result<(), String> {
    if d.id.is_empty()
        || !d
            .id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_-".contains(&b))
    {
        return Err("id must contain lowercase letters, digits, underscores or hyphens".into());
    }
    Ok(())
}

fn validate(d: &Descriptor) -> Result<(), String> {
    validate_identity(d)?;
    if d.name.is_empty() || d.label.is_empty() {
        return Err("name and label are required".into());
    }
    validate_transcript(&d.transcript)
}

fn validate_transcript(t: &Transcript) -> Result<(), String> {
    for path in [&t.root, &t.metadata_root] {
        if path.contains("://") {
            return Err("transcript roots must be local paths".into());
        }
    }
    glob::Pattern::new(&t.pattern).map_err(|e| e.to_string())?;
    if !["", "cwd", "session", "pid"].contains(&t.key.as_str()) {
        return Err("transcript key must be cwd, session or pid".into());
    }
    Ok(())
}

// Older overrides may mix style or transcript settings with retired launcher fields.
fn remove_launcher_fields(patch: &mut toml::Value) {
    if let Some(table) = patch.as_table_mut() {
        for name in [
            "process_names",
            "process_prefixes",
            "process_wrappers",
            "helpers",
            "cli",
            "acp",
            "working",
        ] {
            table.remove(name);
        }
        if let Some(transcript) = table
            .get_mut("transcript")
            .and_then(toml::Value::as_table_mut)
        {
            transcript.remove("open_pattern");
            transcript.remove("desktop_process");
        }
    }
}

fn read(
    raw: &str,
    base: &BTreeMap<String, toml::Value>,
) -> Result<(Descriptor, toml::Value), String> {
    let mut patch: toml::Value = toml::from_str(raw).map_err(|e| e.to_string())?;
    remove_launcher_fields(&mut patch);
    let id = patch
        .get("id")
        .and_then(toml::Value::as_str)
        .ok_or("descriptor needs an id")?;
    let mut merged = base
        .get(id)
        .cloned()
        .unwrap_or_else(|| toml::Value::Table(Default::default()));
    merge(&mut merged, patch);
    let mut descriptor: Descriptor = merged
        .clone()
        .try_into()
        .map_err(|e: toml::de::Error| e.to_string())?;
    if descriptor.label.is_empty() {
        descriptor.label.clone_from(&descriptor.name);
    }
    validate(&descriptor)?;
    Ok((descriptor, merged))
}

impl Registry {
    /// `config` is the directory containing the local .toml files, not a remote source.
    pub fn load(config: &Path) -> Self {
        let mut base = BTreeMap::new();
        let mut descriptors = BTreeMap::new();
        for file in BUILTIN.files() {
            #[allow(clippy::expect_used)] // Embedded at compile time; tests load every built-in.
            let (d, value) = read(file.contents_utf8().unwrap_or(""), &base).expect("built-in");
            base.insert(d.id.clone(), value);
            descriptors.insert(d.id.clone(), d);
        }
        let mut paths: Vec<_> = fs::read_dir(config)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == "toml"))
            .collect();
        paths.sort();
        let mut errors = Vec::new();
        for path in paths {
            let result = fs::read_to_string(&path)
                .map_err(|e| e.to_string())
                .and_then(|s| read(&s, &base));
            match result {
                Ok((d, value)) => {
                    base.insert(d.id.clone(), value);
                    descriptors.insert(d.id.clone(), d);
                }
                Err(e) => errors.push(format!("{}: {e}", path.display())),
            }
        }
        let mut tools: Vec<_> = descriptors.into_values().collect();
        tools.sort_by_key(|d| (d.order, d.id.clone()));
        Self { tools, errors }
    }
    pub fn get(&self, id: &str) -> Option<&Descriptor> {
        self.tools.iter().find(|d| d.id == id)
    }
    pub fn public(&self) -> Vec<Value> {
        self.tools.iter().map(Descriptor::public).collect()
    }
}

pub fn for_home(home: &Path) -> Arc<Registry> {
    REGISTRIES
        .lock()
        .entry(home.to_owned())
        .or_insert_with(|| {
            let registry = Registry::load(&home.join(".config/zeroshot-world/harnesses"));
            for error in &registry.errors {
                eprintln!("harness descriptor: {error}");
            }
            Arc::new(registry)
        })
        .clone()
}
pub fn registry() -> &'static Registry {
    &CURRENT
}
pub fn get(id: &str) -> Option<&'static Descriptor> {
    registry().get(id)
}
pub fn format(id: &str) -> Format {
    get(id).map_or(Format::None, |d| d.format)
}
