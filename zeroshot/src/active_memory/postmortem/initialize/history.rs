use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::fs;
use std::path::{Path, PathBuf};

use openengine_cluster_protocol::{Cursor, RunId, TerminalResult, is_canonical_uuid_v7};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{HistoricalRun, Ignore, Result, Session, files, invalid};
use super::super::{MainRunFacts, evidence};
use crate::active_memory::{MemorySnapshot, ScopeQuery};
use crate::active_memory::runtime::{authored_graph_hash, repository_key};
use crate::v2_run_ledger::{RunLedger, RunPhase, StoredRun};
use crate::native_v2_observability::lineage::{UnrecordedCut, run_position};

pub(super) struct LoadedRun {
    run_id: RunId,
    stored: StoredRun,
    terminal: TerminalResult,
    ledger: Arc<dyn RunLedger>,
    parts: Vec<(RunId, StoredRun, Arc<dyn RunLedger>)>,
}

impl LoadedRun {
    pub(super) fn facts(&self) -> MainRunFacts<'_> {
        MainRunFacts {
            run_id: &self.run_id,
            admitted: &self.stored.admitted,
            snapshot: &self.stored.snapshot,
            primary_terminal: &self.terminal,
            ledger: self.ledger.as_ref(),
        }
    }

    pub(super) fn proposal_context<'a>(
        &'a self,
        context: super::super::proposals::LessonContext<'a>,
        evidence: &'a evidence::FrozenEvidence,
        supplied: Option<crate::active_memory::SuppliedMemoryManifest>,
    ) -> super::super::proposals::ProposalContext<'a> {
        super::super::proposals::ProposalContext::new(context, self.facts(), evidence, supplied)
    }

    pub(super) fn export_definition(&self, directory: &Path) -> Result<PathBuf> {
        let path = directory.join(format!(
            "{}-{}-definition.json",
            evidence::public_run(&self.facts()).as_str(),
            super::files::digest(&super::super::definition::document(&self.stored.admitted))?
        ));
        files::write(
            &path,
            &super::super::definition::document(&self.stored.admitted),
        )?;
        Ok(path)
    }

    pub(super) async fn evidence(&self) -> Result<evidence::FrozenEvidence> {
        let mut evidence = evidence::collect(self.facts(), Vec::new())
            .await
            .map_err(|_| invalid("historical main-run evidence unavailable"))?;
        for (owner, stored, ledger) in &self.parts {
            let facts = MainRunFacts {
                run_id: owner,
                admitted: &stored.admitted,
                snapshot: &stored.snapshot,
                primary_terminal: &self.terminal,
                ledger: ledger.as_ref(),
            };
            let next = evidence::collect(facts, Vec::new())
                .await
                .map_err(|_| invalid("historical main-run evidence unavailable"))?;
            evidence.merge(next);
        }
        evidence.document["initialization"] = json!({"historical":true,"native_tool_receipts_available":false,
            "limitation":"Tool receipts were not persisted. For discovery, cite the proposed historical node's own supplied completion position; transcripts are supporting context only. Do not infer tool activity from model latency or invent hook:<seq> citations."});
        Ok(evidence)
    }
}

pub(super) struct LoadedDiscovery {
    loaded: LoadedRun,
    evidence: evidence::FrozenEvidence,
    snapshot: MemorySnapshot,
}

pub(super) async fn discovery(session: &Session, run: &HistoricalRun) -> Result<LoadedDiscovery> {
    let loaded = open(
        &session.state_root,
        &run.run_id,
        run.definition_position.as_ref(),
    )
    .await?;
    let evidence = loaded.evidence().await?;
    let snapshot = session.scoped_snapshot(run);
    Ok(LoadedDiscovery {
        loaded,
        evidence,
        snapshot,
    })
}

impl LoadedDiscovery {
    pub(super) fn context<'a>(
        &'a self,
        session: &'a Session,
        run: &'a HistoricalRun,
    ) -> super::super::proposals::ProposalContext<'a> {
        self.loaded.proposal_context(
            session.lesson_context(run, &self.snapshot),
            &self.evidence,
            None,
        )
    }
    pub(super) fn export_definition(&self, directory: &Path) -> Result<PathBuf> {
        self.loaded.export_definition(directory)
    }
}

/// Read only committed, surviving history. The executable is never used by this reader.
fn backend(root: &Path) -> crate::native_v2_cli::local::LocalCliBackend {
    crate::native_v2_cli::local::LocalCliBackend::new(
        root.to_owned(),
        PathBuf::new(),
        root.to_owned(),
        PathBuf::from("git"),
    )
}

pub(super) async fn open(root: &Path, run_id: &RunId, at: Option<&Cursor>) -> Result<LoadedRun> {
    if !is_canonical_uuid_v7(run_id) {
        return Err(invalid("invalid local history run ID"));
    }
    let backend = backend(root);
    let family = backend
        .lineage(run_id)
        .await
        .map_err(|_| invalid("historical lineage unavailable"))?;
    if family.root() != run_id {
        return Err(invalid("use the original submission ID"));
    }
    let root_ledger = backend
        .history_ledger(run_id)
        .map_err(|_| invalid("historical ledger unavailable"))?;
    let original = root_ledger
        .get(run_id)
        .await
        .map_err(|_| invalid("historical run unavailable"))?
        .ok_or_else(|| invalid("historical run unavailable"))?;
    crate::native_v2_observability::lineage::verify_public_root(root_ledger.as_ref(), &original)
        .await
        .map_err(|_| invalid("historical submission identity unavailable"))?;
    let timeline = backend
        .history_timeline(&family, UnrecordedCut::Refuse)
        .await
        .map_err(|_| invalid("exact historical boundary unavailable"))?;
    let head = backend
        .history_ledger(family.current())
        .map_err(|_| invalid("historical ledger unavailable"))?;
    let terminal = finished_primary(
        &head
            .get(family.current())
            .await
            .map_err(|_| invalid("historical run unavailable"))?
            .ok_or_else(|| invalid("historical run missing"))?,
    )?;
    let mut parts = Vec::new();
    for range in &timeline.ranges {
        let ledger = backend
            .history_ledger(&range.part_id)
            .map_err(|_| invalid("historical ledger unavailable"))?;
        let mut stored = ledger
            .get(&range.part_id)
            .await
            .map_err(|_| invalid("historical run unavailable"))?
            .ok_or_else(|| invalid("historical run missing"))?;
        if stored
            .admitted
            .public_run_id
            .as_ref()
            .is_some_and(|id| id != run_id)
        {
            return Err(invalid("historical submission identity unavailable"));
        }
        // Legacy records gain a public identity only after reciprocal lineage verification.
        stored.admitted.public_run_id = Some(run_id.clone());
        if range.through_cursor == stored.snapshot.cursor {
            parts.push((range.part_id.clone(), stored, ledger));
            continue;
        }
        stored.snapshot = surviving_snapshot(&stored, ledger.as_ref(), range).await?;
        parts.push((range.part_id.clone(), stored, ledger));
    }
    let selected = match at {
        Some(at) => parts
            .iter()
            .position(|(owner, _, _)| {
                run_position(run_id, owner, &crate::v2_run_ledger::initial_cursor()) == *at
            })
            .ok_or_else(|| invalid("historical definition position unavailable"))?,
        None => parts
            .len()
            .checked_sub(1)
            .ok_or_else(|| invalid("historical run unavailable"))?,
    };
    let (owner, stored, ledger) = parts.remove(selected);
    // A definition's specialists may use only evidence from that graph and repository authority.
    parts.retain(|(_, part, _)| {
        part.admitted.graph == stored.admitted.graph
            && part.admitted.source == stored.admitted.source
            && part.admitted.workspace == stored.admitted.workspace
    });
    Ok(LoadedRun {
        run_id: owner,
        stored,
        terminal,
        ledger,
        parts,
    })
}

async fn surviving_snapshot(
    stored: &StoredRun,
    ledger: &dyn RunLedger,
    range: &crate::native_v2_observability::history::timeline::SurvivingLedgerRange,
) -> Result<crate::v2_run_ledger::RunSnapshot> {
    let mut snapshot = stored.snapshot.replay_seed();
    let mut cursor = crate::v2_run_ledger::initial_cursor();
    let stop = crate::v2_run_ledger::cursor_sequence(&range.through_cursor)?;
    while crate::v2_run_ledger::cursor_sequence(&cursor)? < stop {
        let page = ledger
            .snapshot_and_tail(&range.part_id, Some(&cursor))
            .await?;
        let before = cursor.clone();
        for event in page.events {
            if crate::v2_run_ledger::cursor_sequence(&event.cursor)? > stop {
                break;
            }
            crate::v2_run_ledger::apply_stored_event(&mut snapshot, &event)?;
            cursor = event.cursor;
        }
        if cursor == before {
            return Err(invalid("historical prefix unavailable"));
        }
    }
    Ok(snapshot)
}

fn finished_primary(stored: &StoredRun) -> Result<TerminalResult> {
    let snapshot = &stored.snapshot;
    if snapshot.phase != RunPhase::Finished
        || snapshot.terminal.is_none()
        || snapshot.active_executions().next().is_some()
    {
        return Err(invalid("run is unfinished or cleanup is unconfirmed"));
    }
    snapshot
        .primary_graph
        .as_ref()
        .map(|primary| primary.result.clone())
        .or_else(|| snapshot.terminal.clone())
        .ok_or_else(|| invalid("primary outcome unavailable"))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorkspaceProjection {
    workspace: PathBuf,
}

pub(super) async fn inventory(
    root: &Path,
    directory: &Path,
    filters: &Ignore,
) -> Result<(Vec<HistoricalRun>, Vec<Value>)> {
    let entries = match fs::read_dir(root.join("runs")) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok((Vec::new(), Vec::new()));
        }
        Err(error) => return Err(error.into()),
    };
    let mut ids = entries
        .map(|entry| entry.map(entry_id))
        .collect::<std::io::Result<Vec<_>>>()?
        .into_iter()
        .flatten()
        .collect::<Vec<_>>();
    ids.sort_by(|left, right| right.as_str().cmp(left.as_str()));
    let mut checkouts = super::checkouts::Cache::new();
    let mut runs = Vec::new();
    let mut excluded = Vec::new();
    let backend = backend(root);
    let mut seen = BTreeSet::new();
    for id in ids {
        let family = match backend.lineage(&id).await {
            Ok(family) => family,
            Err(_) => {
                excluded.push(json!({"reason":"historical lineage unavailable"}));
                continue;
            }
        };
        let run_id = family.root();
        if !seen.insert(run_id.clone()) {
            continue;
        }
        let timeline = match backend
            .history_timeline(&family, UnrecordedCut::Refuse)
            .await
        {
            Ok(timeline) => timeline,
            Err(_) => {
                excluded.push(
                    json!({"run_id":run_id,"reason":"exact historical boundary unavailable"}),
                );
                continue;
            }
        };
        let mut scopes = BTreeSet::new();
        for range in timeline.ranges.iter().rev() {
            let at = run_position(
                run_id,
                &range.part_id,
                &crate::v2_run_ledger::initial_cursor(),
            );
            match qualify(
                &InventoryContext {
                    root,
                    directory,
                    filters,
                },
                run_id,
                &at,
                &mut checkouts,
            )
            .await
            {
                Ok(run) => {
                    let key = (run.graph_hash.clone(), run.repository.clone());
                    if scopes.insert(key) {
                        runs.push(run);
                    }
                }
                Err(error) => excluded.push(json!({"run_id":run_id,"reason":error.to_string()})),
            }
        }
    }
    Ok((runs, excluded))
}

fn entry_id(entry: fs::DirEntry) -> Option<RunId> {
    let name = entry.file_name().to_str()?.to_owned();
    let id = RunId::new(name);
    is_canonical_uuid_v7(&id).then_some(id)
}

struct InventoryContext<'a> {
    root: &'a Path,
    directory: &'a Path,
    filters: &'a Ignore,
}

async fn qualify(
    context: &InventoryContext<'_>,
    run_id: &RunId,
    at: &Cursor,
    cache: &mut super::checkouts::Cache,
) -> Result<HistoricalRun> {
    let loaded = open(context.root, run_id, Some(at)).await?;
    let admitted = &loaded.stored.admitted;
    let graph_hash = authored_graph_hash(admitted)?;
    let graph_name = admitted.graph.root.name().as_str().to_owned();
    if context.filters.excludes_graph(&graph_name, &graph_hash) {
        return Err(invalid("graph is ignored"));
    }
    ensure_collectible(&loaded)?;
    let projection: WorkspaceProjection = files::read(
        &context
            .root
            .join("runs")
            .join(loaded.run_id.as_str())
            .join("workspace-recovery.json"),
    )?;
    let config = admitted.runtime.active_memory();
    if admitted.workspace.is_some() {
        if !projection.workspace.is_absolute() {
            return Err(invalid("recorded workspace must be absolute"));
        }
        return Ok(HistoricalRun {
            run_id: run_id.clone(),
            definition_position: Some(at.clone()),
            title: admitted.title.as_str().to_owned(),
            graph_hash,
            graph_name,
            workspace: projection.workspace,
            repository: None,
            remote_key: None,
            repository_aliases: Default::default(),
            repository_enabled: false,
            graph_enabled: config.graph,
            tasks: Vec::new(),
        });
    }
    let checkout = resolve_checkout(context, &loaded, &projection.workspace, cache).await?;
    Ok(HistoricalRun {
        run_id: run_id.clone(),
        definition_position: Some(at.clone()),
        title: admitted.title.as_str().to_owned(),
        graph_hash,
        graph_name,
        workspace: checkout.workspace,
        repository: Some(checkout.repository),
        remote_key: checkout.remote_key,
        repository_aliases: checkout.aliases,
        repository_enabled: config.repository,
        graph_enabled: config.graph,
        tasks: Vec::new(),
    })
}

async fn resolve_checkout(
    context: &InventoryContext<'_>,
    loaded: &LoadedRun,
    workspace: &Path,
    cache: &mut super::checkouts::Cache,
) -> Result<super::checkouts::Checkout> {
    let admitted = &loaded.stored.admitted;
    let mut aliases = super::filters::repository_aliases(workspace, admitted.source.as_ref());
    let historical_key = repository_key(admitted, workspace);
    aliases.insert(historical_key.clone());
    if context.filters.excludes_repository(&aliases) {
        return Err(invalid("repository is ignored"));
    }
    let mut checkout =
        super::checkouts::resolve(workspace, (context.root, context.directory), cache).await?;
    if admitted.source.is_some() && !checkout.aliases.contains(&historical_key) {
        return Err(invalid(
            "recorded checkout now has a different repository identity",
        ));
    }
    checkout.aliases.extend(aliases);
    if context.filters.excludes_repository(&checkout.aliases) {
        return Err(invalid("repository is ignored"));
    }
    Ok(checkout)
}

fn ensure_collectible(loaded: &LoadedRun) -> Result<()> {
    let admitted = &loaded.stored.admitted;
    let config = admitted.runtime.active_memory();
    if !config.graph && (!config.repository || admitted.workspace.is_some()) {
        return Err(invalid("repository and graph memory were opted out"));
    }
    if !std::iter::once(&loaded.stored)
        .chain(loaded.parts.iter().map(|(_, stored, _)| stored))
        .any(|stored| {
            stored.snapshot.executions.values().any(|node| {
                matches!(
                    admitted.runtime.nodes().get(&node.reference.node),
                    Some(crate::native_v2_contract::NodeRuntimeBinding::Agent { .. })
                )
            })
        })
    {
        return Err(invalid("no main agent execution evidence"));
    }
    Ok(())
}

pub(super) fn snapshot(session: &Session, runs: &[HistoricalRun]) -> Result<MemorySnapshot> {
    let store = session.store()?;
    let mut lessons = BTreeMap::new();
    let mut generation = 0;
    for run in runs {
        let snapshot = store.snapshot(&ScopeQuery {
            repository: run.repository.clone(),
            graph_hash: Some(run.graph_hash.clone()),
            node_id: None,
            repository_lessons: run.repository_enabled,
            graph_lessons: run.graph_enabled,
        })?;
        generation = snapshot.generation;
        for lesson in snapshot.lessons {
            lessons.insert(lesson.id.clone(), lesson);
        }
    }
    Ok(MemorySnapshot {
        generation,
        lessons: lessons.into_values().collect(),
    })
}
