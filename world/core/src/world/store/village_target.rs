//! Resolve a file village against the advertised targets before reading its checkout.
use serde_json::Value;

pub(crate) struct VillageSource {
    pub checkout: String,
    pub canonical: String,
    pub head: Option<String>,
    pub files: Vec<crate::repo::village::ActiveFile>,
}

/// What a village of the repository `id` or `name` in snapshot `data` reads: its checkout, canonical root and head, and
/// the files agents are working on in it. The live map and headless renders resolve villages the same way.
pub(crate) fn source_in(
    data: &Value,
    id: Option<&str>,
    name: Option<&str>,
) -> Option<VillageSource> {
    let factories = data["factories"].as_array()?;
    let target = VillageTarget::resolve(factories, id, name)?;
    let entry = target.entry;
    let root = crate::repo::checkouts::working_root(entry)?;
    let mut files = data["externalAgents"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|a| a["state"] == "working" && a["worktree"] == true)
        .filter(|a| target.includes_agent(a))
        .filter_map(|a| {
            Some(crate::repo::village::ActiveFile {
                checkout: a["checkoutRoot"].as_str()?.into(),
                path: a["file"].as_str()?.into(),
            })
        })
        .collect::<Vec<_>>();
    files.sort();
    files.dedup();
    Some(VillageSource {
        checkout: root.into(),
        canonical: entry["repoRoot"].as_str().unwrap_or(root).into(),
        head: entry["settlement"]["head"].as_str().map(String::from),
        files,
    })
}

pub(super) struct VillageTarget<'a> {
    pub entry: &'a Value,
    id: Option<&'a str>,
    name: &'a str,
    unique_id: bool,
    unique_name: bool,
}

impl<'a> VillageTarget<'a> {
    pub fn resolve(factories: &'a [Value], id: Option<&str>, name: Option<&str>) -> Option<Self> {
        let entry = select_entry(factories, id, name)?;
        let id = entry["repoId"].as_str();
        let name = entry["factory"].as_str()?;
        Some(Self {
            entry,
            id,
            name,
            unique_id: id
                .is_some_and(|id| unique(factories.iter().filter(|f| f["repoId"] == id)).is_some()),
            unique_name: unique(factories.iter().filter(|f| f["factory"] == name)).is_some(),
        })
    }

    pub fn includes_agent(&self, agent: &Value) -> bool {
        let named = agent["attachedTo"] == self.name;
        match agent["repoId"].as_str() {
            Some(id) => self.id == Some(id) && (self.unique_id || named),
            None => self.unique_name && named,
        }
    }
}

fn unique<T>(mut items: impl Iterator<Item = T>) -> Option<T> {
    let first = items.next()?;
    items.next().is_none().then_some(first)
}

fn select_entry<'a>(
    factories: &'a [Value],
    id: Option<&str>,
    name: Option<&str>,
) -> Option<&'a Value> {
    let matching = factories
        .iter()
        .filter(|f| id.is_none_or(|id| f["repoId"] == id));
    if id.is_some()
        && let Some(entry) = unique(matching.clone())
    {
        return Some(entry);
    }
    let name = name?;
    unique(matching.filter(|f| f["factory"] == name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn duplicate_names_and_checkouts_require_an_unambiguous_binding() {
        let entries = [
            json!({"factory": "api", "repoId": "tools/api"}),
            json!({"factory": "api", "repoId": "studio/api"}),
            json!({"factory": "release", "repoId": "studio/api"}),
        ];
        let find = |id, name| VillageTarget::resolve(&entries, id, name);
        assert!(find(None, Some("api")).is_none());
        assert!(find(Some("unknown"), Some("api")).is_none());
        assert!(find(Some("studio/api"), None).is_none());
        assert_eq!(find(None, Some("release")).unwrap().entry, &entries[2]);
        let selected = find(Some("studio/api"), Some("api")).unwrap();
        assert_eq!(selected.entry, &entries[1]);
        assert!(selected.includes_agent(&json!({"repoId": "studio/api", "attachedTo": "api"})));
        assert!(
            !selected.includes_agent(&json!({"repoId": "studio/api", "attachedTo": "release"}))
        );
        assert!(!selected.includes_agent(&json!({"repoId": "tools/api", "attachedTo": "api"})));
        assert!(!selected.includes_agent(&json!({"attachedTo": "api"})));
        assert_eq!(
            find(Some("tools/api"), Some("old name")).unwrap().entry,
            &entries[0]
        );
    }
}
