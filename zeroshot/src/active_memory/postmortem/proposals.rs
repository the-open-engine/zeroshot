use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::evidence::FrozenEvidence;
use super::plan::Role;
use super::{BuiltinPostmortemConfig, MainRunFacts};
use crate::active_memory::source_guard::{SourceGuard, source_bound};
use crate::active_memory::{
    Lesson, LessonDraft, LessonEvidence, LessonMutation, LessonScope, MAX_STORE_BYTES,
    SuppliedMemoryManifest,
};

/// Scope and frozen cards used by validation; this carries no store or provider capability.
#[derive(Clone, Copy)]
pub(super) struct LessonContext<'a> {
    pub snapshot: &'a crate::active_memory::MemorySnapshot,
    pub repository: &'a Option<String>,
    pub graph_hash: &'a str,
    pub workspace: &'a std::path::Path,
}

impl<'a> From<&'a BuiltinPostmortemConfig> for LessonContext<'a> {
    fn from(config: &'a BuiltinPostmortemConfig) -> Self {
        Self {
            snapshot: &config.snapshot,
            repository: &config.repository,
            graph_hash: &config.graph_hash,
            workspace: &config.workspace,
        }
    }
}

/// Only validation stages and host-owned field names enter diagnostics, never proposal text.
#[derive(Debug, thiserror::Error)]
pub(super) enum ProposalRejection {
    #[error("invalid output shape or serialized size")]
    Output,
    #[error("incomplete or invalid maintenance reconciliation")]
    Maintenance,
    #[error("disabled scope or unknown executed node")]
    Node,
    #[error("invalid evidence references")]
    References,
    #[error("cited references do not include observed main-run evidence for this node")]
    Evidence,
    #[error("current repository source does not verify the proposed associations")]
    Source,
    #[error("source-dependent maintenance deferred: source provenance is unknown or incompatible")]
    SourceAuthority,
    #[error("invalid lesson scope")]
    Scope,
    #[error("invalid lesson card: {0}")]
    Card(crate::active_memory::ActiveMemoryError),
}

#[derive(Default)]
pub(super) struct AdmittedProposals {
    pub(super) mutations: Vec<LessonMutation>,
    pub(super) rejections: Vec<String>,
}

pub(super) struct ProposalContext<'a> {
    config: LessonContext<'a>,
    request: MainRunFacts<'a>,
    evidence: &'a FrozenEvidence,
    supplied: Option<SuppliedMemoryManifest>,
    supplied_lessons: BTreeMap<String, Lesson>,
    actual_nodes: BTreeSet<String>,
    original: Option<&'a crate::active_memory::MemorySnapshot>,
    findings: BTreeMap<String, Lesson>,
    initial_proposals: BTreeMap<String, LessonMutation>,
    previous_proposals: BTreeMap<String, LessonMutation>,
    publication_retry: bool,
    definition_file: Option<std::path::PathBuf>,
    retained_evidence: Option<std::path::PathBuf>,
    source: Option<&'a SourceGuard>,
}

impl<'a> ProposalContext<'a> {
    pub(super) fn new(
        config: impl Into<LessonContext<'a>>,
        request: impl Into<MainRunFacts<'a>>,
        evidence: &'a FrozenEvidence,
        supplied: Option<SuppliedMemoryManifest>,
    ) -> Self {
        let config = config.into();
        let request = request.into();
        let versions = supplied
            .as_ref()
            .map(|manifest| manifest.lessons.iter().cloned().collect::<BTreeSet<_>>())
            .unwrap_or_default();
        let supplied_lessons = config
            .snapshot
            .lessons
            .iter()
            .filter(|lesson| versions.contains(&lesson.version()))
            .map(|lesson| (lesson.id.clone(), lesson.clone()))
            .collect();
        let actual_nodes = request
            .snapshot
            .executions
            .values()
            .filter(|node| {
                matches!(
                    request.admitted.runtime.nodes().get(&node.reference.node),
                    Some(crate::native_v2_contract::NodeRuntimeBinding::Agent { .. })
                )
            })
            .map(|node| node.reference.node.as_str().to_owned())
            .collect();
        Self {
            config,
            request,
            evidence,
            supplied,
            supplied_lessons,
            actual_nodes,
            original: None,
            findings: BTreeMap::new(),
            initial_proposals: BTreeMap::new(),
            previous_proposals: BTreeMap::new(),
            publication_retry: false,
            definition_file: None,
            retained_evidence: None,
            source: None,
        }
    }

    pub(super) fn refreshed(
        mut self,
        latest: &'a crate::active_memory::MemorySnapshot,
    ) -> Result<Self, super::PostmortemError> {
        self.validate_manifest()
            .map_err(|_| super::PostmortemError::Preparation)?;
        self.original = Some(self.config.snapshot);
        if self.supplied.is_some() {
            self.supplied_lessons = latest
                .lessons
                .iter()
                .filter(|lesson| {
                    self.supplied_lessons.contains_key(&lesson.id)
                        || !self
                            .config
                            .snapshot
                            .lessons
                            .iter()
                            .any(|old| old == *lesson)
                })
                .map(|lesson| (lesson.id.clone(), lesson.clone()))
                .collect();
        }
        self.config.snapshot = latest;
        Ok(self)
    }

    pub(super) fn include_findings(
        &mut self,
        findings: &[LessonMutation],
        previous: &[LessonMutation],
    ) -> Result<(), super::PostmortemError> {
        if self.supplied.is_none() {
            return Err(super::PostmortemError::Preparation);
        }
        self.publication_retry = true;
        self.initial_proposals = findings
            .iter()
            .map(|mutation| (mutation.id().to_owned(), mutation.clone()))
            .collect();
        self.previous_proposals = previous
            .iter()
            .map(|mutation| (mutation.id().to_owned(), mutation.clone()))
            .collect();
        // Reconsider current cards as well as validated discoveries, including ID collisions.
        self.supplied_lessons = self
            .config
            .snapshot
            .lessons
            .iter()
            .map(|lesson| (lesson.id.clone(), lesson.clone()))
            .collect();
        for finding in findings {
            if let LessonMutation::Upsert {
                draft,
                expected_revision: None,
            } = finding
            {
                let lesson = draft.as_ref().clone().into_lesson(1);
                self.findings.insert(lesson.id.clone(), lesson.clone());
                self.supplied_lessons
                    .entry(lesson.id.clone())
                    .or_insert(lesson);
            }
        }
        Ok(())
    }

    fn change(&self, id: &str) -> Value {
        let before = self
            .original
            .and_then(|snapshot| snapshot.lessons.iter().find(|lesson| lesson.id == id));
        let after = self
            .config
            .snapshot
            .lessons
            .iter()
            .find(|lesson| lesson.id == id);
        let source_change_allowed = self.supplied_lessons.get(id).is_some_and(|lesson| {
            !source_bound(&lesson.scope) || self.source.is_some_and(|source| source.permits(lesson))
        });
        json!({"before":before,"current":after,"run_finding":self.findings.get(id),"initial_proposal":self.initial_proposals.get(id),"previous_proposal":self.previous_proposals.get(id),"worker_received":before.is_some_and(|lesson| self.supplied.as_ref().is_some_and(|manifest| manifest.lessons.contains(&lesson.version()))),"source_change_allowed":source_change_allowed})
    }

    pub(super) fn with_source(mut self, source: &'a SourceGuard) -> Self {
        self.source = Some(source);
        self
    }

    pub(super) fn with_definition_file(mut self, path: Option<&std::path::Path>) -> Self {
        self.definition_file = path.map(std::path::Path::to_path_buf);
        self
    }

    pub(super) fn with_retained_evidence(mut self, path: Option<&std::path::Path>) -> Self {
        self.retained_evidence = path.map(std::path::Path::to_owned);
        self
    }

    pub(super) fn role_enabled(&self, role: Role) -> bool {
        let settings = self.request.admitted.runtime.active_memory();
        match role {
            Role::GraphMaintenance | Role::Graph => settings.graph,
            Role::RepositoryMaintenance | Role::Repository => {
                settings.repository && self.config.repository.is_some()
            }
        }
    }

    pub(super) fn inputs(&self, role: Role) -> Result<Vec<Value>, ()> {
        let mut evidence = self.evidence.document.clone();
        if role != Role::RepositoryMaintenance {
            if let Some(evidence) = evidence.as_object_mut() {
                evidence.remove("lesson_deliveries");
            }
        }
        if let Some(path) = &self.definition_file {
            super::definition::reference(&mut evidence, path);
        }
        if role == Role::RepositoryMaintenance && self.retained_evidence.is_some() {
            // Repository batches receive only matching receipts. Full retained evidence is shared
            // once on disk, outside the checkout, with read-only provider access.
            evidence = json!({"run_id":self.request.run_id,"primary_terminal":self.request.primary_terminal,
                "retained_evidence_file":self.retained_evidence,"lesson_deliveries":[]});
        }
        let mut input = super::context_budget::base(json!({
            "role":role.name(), "repository":self.config.repository, "graph_hash":self.config.graph_hash,
            "scope_controls":{"repository":self.request.admitted.runtime.active_memory().repository,
                "graph":self.request.admitted.runtime.active_memory().graph},
            "manifest_known":self.supplied.is_some(),
            "source_basis":self.source.and_then(SourceGuard::reference),
            "publication_retry":self.publication_retry,
            "lesson_changes":{},
            "supplied_lessons":{},
            "supplied_manifest_total":self.supplied_lessons.values().filter(|lesson| role.accepts_scope(&lesson.scope)).count(),
            "maintenance_batch":null,
            "known_lesson_count":self.config.snapshot.lessons.iter().filter(|lesson| role.accepts_scope(&lesson.scope)).count(),
            "existing_lessons_truncated":false,
            "existing_lessons":[],
            "evidence":evidence,
        }));
        if super::context_budget::encoded_size(&input)
            > super::context_budget::MAX_INPUT_BYTES - 4096
        {
            return Err(());
        }
        if role.is_maintenance() {
            self.maintenance_inputs(role, input)
        } else {
            self.append_existing(role, &mut input);
            Ok(vec![input])
        }
    }

    fn maintenance_inputs(&self, role: Role, template: Value) -> Result<Vec<Value>, ()> {
        self.validate_manifest()?;
        let mut entries = self
            .supplied_lessons
            .iter()
            .filter(|(_, lesson)| role.accepts_scope(&lesson.scope))
            .map(|(id, lesson)| (id.clone(), json!({"card":lesson,"change":self.change(id)})))
            .collect::<BTreeMap<_, _>>();
        if let Some(original) = self.original {
            for lesson in original
                .lessons
                .iter()
                .filter(|lesson| role.accepts_scope(&lesson.scope))
            {
                if !self
                    .config
                    .snapshot
                    .lessons
                    .iter()
                    .any(|current| current.id == lesson.id)
                {
                    entries.insert(
                        lesson.id.clone(),
                        json!({"card":null,"change":self.change(&lesson.id)}),
                    );
                }
            }
        }
        if role == Role::RepositoryMaintenance && self.retained_evidence.is_some() {
            // Retired records have no decision to make. Their tombstones remain publication
            // preconditions; they must not consume count-balanced reviewer slots.
            entries.retain(|_, entry| !entry["card"].is_null());
            return self.repository_batches(entries, template);
        }
        let mut batches = Vec::new();
        let mut input = template.clone();
        for entry in entries {
            Self::append_batch_entry(&mut batches, &mut input, &template, entry)?;
        }
        batches.push(input);
        let total = batches.len();
        for (index, input) in batches.iter_mut().enumerate() {
            input["maintenance_batch"] = json!({"index":index + 1,"total":total});
        }
        Ok(batches)
    }

    pub(super) fn supplied_ids(&self, role: Role) -> BTreeSet<String> {
        self.supplied_lessons
            .values()
            .filter(|lesson| role.accepts_scope(&lesson.scope))
            .map(|lesson| lesson.id.clone())
            .collect()
    }

    fn repository_batches(
        &self,
        entries: BTreeMap<String, Value>,
        template: Value,
    ) -> Result<Vec<Value>, ()> {
        let mut groups = BTreeMap::<String, Vec<(String, Value)>>::new();
        for (id, value) in entries {
            let matched = self.evidence.document["lesson_deliveries"]
                .as_array()
                .and_then(|items| {
                    items
                        .iter()
                        .find(|item| item["lesson"]["id"].as_str() == Some(&id))
                });
            // Missing historical triggers never exclude a lesson. Fall back to associations.
            let key = matched
                .map(|item| item["trigger"].to_string())
                .unwrap_or_else(|| value["card"]["scope"]["files"].to_string());
            groups.entry(key).or_default().push((id, value));
        }
        let total: usize = groups.values().map(Vec::len).sum();
        if total == 0 {
            return Ok(Vec::new());
        }
        for count in total.div_ceil(30)..=total {
            let assignments = super::batching::balance(&groups, count);
            if let Some(batches) = self.balanced_batches(assignments, &template) {
                return Ok(batches);
            }
        }
        Err(())
    }

    fn balanced_batches(
        &self,
        assignments: Vec<Vec<(String, Value)>>,
        template: &Value,
    ) -> Option<Vec<Value>> {
        let count = assignments.len();
        let mut batches = Vec::new();
        for (index, assigned) in assignments.into_iter().enumerate() {
            let mut input = template.clone();
            self.batch_evidence(&mut input, &assigned);
            for (id, value) in assigned {
                if !Self::add_entry(&mut input, &id, &value) {
                    return None;
                }
            }
            input["maintenance_batch"] = json!({"index":index + 1,"total":count});
            batches.push(input);
        }
        Some(batches)
    }

    fn batch_evidence(&self, input: &mut Value, assigned: &[(String, Value)]) {
        let ids = assigned
            .iter()
            .map(|(id, _)| id.as_str())
            .collect::<BTreeSet<_>>();
        let deliveries = self.evidence.document["lesson_deliveries"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|item| {
                item["lesson"]["id"]
                    .as_str()
                    .is_some_and(|id| ids.contains(id))
            })
            .cloned()
            .collect::<Vec<_>>();
        let sequences = deliveries
            .iter()
            .filter_map(|item| item["tool_seq"].as_u64())
            .collect::<BTreeSet<_>>();
        let tools = self.evidence.document["tool_observations"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|item| {
                item["seq"]
                    .as_u64()
                    .is_some_and(|seq| sequences.contains(&seq))
            })
            .cloned()
            .collect::<Vec<_>>();
        input["evidence"]["lesson_deliveries"] = json!(deliveries);
        // Give reviewers exact citations, not receipt numbers to reinterpret as ledger cursors.
        let references = tools
            .iter()
            .filter_map(|tool| tool["seq"].as_u64())
            .map(|seq| super::evidence::public_reference(&self.request, &format!("hook:{seq}")))
            .filter(|reference| self.evidence.references.contains(reference))
            .collect::<BTreeSet<_>>();
        input["evidence"]["current_run_references"] = json!(references);
        input["evidence"]["tool_observations"] = json!(tools);
    }

    fn append_batch_entry(
        batches: &mut Vec<Value>,
        input: &mut Value,
        template: &Value,
        entry: (String, Value),
    ) -> Result<(), ()> {
        let (id, value) = entry;
        if Self::add_entry(input, &id, &value) {
            return Ok(());
        }
        if input["lesson_changes"].as_object().ok_or(())?.is_empty() {
            return Err(());
        }
        batches.push(std::mem::replace(input, template.clone()));
        if !Self::add_entry(input, &id, &value) {
            return Err(());
        }
        Ok(())
    }

    fn validate_manifest(&self) -> Result<(), ()> {
        if self.original.is_none()
            && self
                .supplied
                .as_ref()
                .is_some_and(|manifest| manifest.lessons.len() != self.supplied_lessons.len())
        {
            return Err(());
        }
        Ok(())
    }

    fn add_entry(input: &mut Value, id: &str, value: &Value) -> bool {
        if !value["card"].is_null()
            && !super::context_budget::add_object(
                input,
                "supplied_lessons",
                id,
                value["card"].clone(),
            )
        {
            return false;
        }
        if super::context_budget::add_object(input, "lesson_changes", id, value["change"].clone()) {
            return true;
        }
        if let Some(cards) = input["supplied_lessons"].as_object_mut() {
            cards.remove(id);
        }
        false
    }

    fn append_existing(&self, role: Role, input: &mut Value) {
        let mut included = 0;
        for lesson in self
            .config
            .snapshot
            .lessons
            .iter()
            .filter(|lesson| role.accepts_scope(&lesson.scope))
        {
            let card = json!({"id":lesson.id,"revision":lesson.revision,"scope":lesson.scope,
                "title":lesson.title,"recommendation":lesson.recommendation});
            if !super::context_budget::add_array(input, "existing_lessons", card) {
                break;
            }
            included += 1;
        }
        input["existing_lessons_truncated"] =
            json!(included < input["known_lesson_count"].as_u64().unwrap_or_default() as usize);
    }

    pub(super) fn mutations(
        &self,
        role: Role,
        input: &Value,
        output: Value,
    ) -> Result<AdmittedProposals, ProposalRejection> {
        if serde_json::to_vec(&output)
            .map_err(|_| ProposalRejection::Output)?
            .len()
            > MAX_STORE_BYTES
        {
            return Err(ProposalRejection::Output);
        }
        if role.is_maintenance() {
            return self
                .maintenance_mutations(role, input, output)
                .map(|mutations| AdmittedProposals {
                    mutations,
                    ..Default::default()
                });
        }
        let output: DiscoveryOutput =
            serde_json::from_value(output).map_err(|_| ProposalRejection::Output)?;
        let mut admitted = AdmittedProposals::default();
        for (index, candidate) in output.lessons.into_iter().enumerate() {
            match self.discovery(role, candidate) {
                Ok(mutation) => admitted.mutations.push(mutation),
                Err(reason) => admitted.rejections.push(format!(
                    "Active Memory {} candidate {} rejected: {reason}",
                    role.name(),
                    index + 1,
                )),
            }
        }
        admitted.mutations.retain(|mutation| {
            let LessonMutation::Upsert { draft, .. } = mutation else {
                return false;
            };
            !self.config.snapshot.lessons.iter().any(|lesson| {
                lesson.id == draft.id
                    || (canonical_scope(&lesson.scope) == draft.scope
                        && normalize(&lesson.recommendation) == normalize(&draft.recommendation))
            })
        });
        Ok(admitted)
    }

    fn maintenance_mutations(
        &self,
        role: Role,
        input: &Value,
        output: Value,
    ) -> Result<Vec<LessonMutation>, ProposalRejection> {
        let output: MaintenanceOutput =
            serde_json::from_value(output).map_err(|_| ProposalRejection::Output)?;
        let mut pending = input["supplied_lessons"]
            .as_object()
            .ok_or(ProposalRejection::Maintenance)?
            .keys()
            .cloned()
            .collect::<BTreeSet<_>>();
        let mut mutations = Vec::new();
        for decision in output.decisions {
            if !pending.remove(&decision.id) {
                return Err(ProposalRejection::Maintenance);
            }
            if let Some(mutation) = self.reconciled_decision(role, decision)? {
                mutations.push(mutation);
            }
        }
        if !pending.is_empty() {
            return Err(ProposalRejection::Maintenance);
        }
        Ok(mutations)
    }

    fn reconciled_decision(
        &self,
        role: Role,
        decision: MaintenanceDecision,
    ) -> Result<Option<LessonMutation>, ProposalRejection> {
        let id = decision.id.clone();
        let keep = decision.action == "keep";
        let mutation = self.maintenance(role, decision)?;
        let is_new = self.findings.contains_key(&id)
            && !self
                .config
                .snapshot
                .lessons
                .iter()
                .any(|lesson| lesson.id == id);
        if !is_new {
            return Ok(mutation);
        }
        Ok(match mutation {
            Some(LessonMutation::Upsert { draft, .. }) => Some(LessonMutation::Upsert {
                draft,
                expected_revision: None,
            }),
            Some(LessonMutation::Delete { .. }) => None,
            None if keep => Some(LessonMutation::Upsert {
                draft: Box::new(self.findings[&id].draft()),
                expected_revision: None,
            }),
            None => None,
        })
    }

    fn discovery(
        &self,
        role: Role,
        candidate: Candidate,
    ) -> Result<LessonMutation, ProposalRejection> {
        self.discovery_evidence(role, &candidate)?;
        let scope = canonical_scope(
            &self
                .discovery_scope(role, &candidate)
                .map_err(|()| ProposalRejection::Scope)?,
        );
        let encoded = serde_json::to_vec(&(&scope, normalize(&candidate.recommendation)))
            .map_err(|_| ProposalRejection::Output)?;
        let digest = Sha256::digest(encoded);
        let mut draft = LessonDraft {
            id: format!("lesson-{:x}", digest),
            scope,
            title: candidate.title,
            recommendation: candidate.recommendation,
            evidence: LessonEvidence {
                run_id: super::evidence::public_run(&self.request)
                    .as_str()
                    .to_owned(),
                node_id: candidate.node_id,
                references: candidate.references,
                costly_recurring_reason: candidate.costly_recurring_reason,
            },
        };
        self.stamp_discovery(&mut draft, role)?;
        validate_advice(&draft).map_err(ProposalRejection::Card)?;
        Ok(LessonMutation::Upsert {
            expected_revision: None,
            draft: Box::new(draft),
        })
    }

    fn discovery_evidence(
        &self,
        role: Role,
        candidate: &Candidate,
    ) -> Result<(), ProposalRejection> {
        if !self.role_enabled(role) || !self.actual_nodes.contains(&candidate.node_id) {
            return Err(ProposalRejection::Node);
        }
        self.references(&candidate.references)
            .map_err(|()| ProposalRejection::References)?;
        if !self
            .evidence
            .impact
            .episodes
            .get(&candidate.node_id)
            .is_some_and(|episode| episode.allows(&candidate.references))
        {
            return Err(ProposalRejection::Evidence);
        }
        if role == Role::Repository {
            self.repository_discovery_source(candidate)
                .map_err(|()| ProposalRejection::Source)?;
        }
        Ok(())
    }

    fn stamp_discovery(
        &self,
        draft: &mut LessonDraft,
        role: Role,
    ) -> Result<(), ProposalRejection> {
        let Some(source) = self.source else {
            return Ok(());
        };
        let node = draft.evidence.node_id.clone();
        let scope = draft.scope.clone();
        source
            .stamp(draft, |references| {
                self.references(references).is_ok()
                    && self
                        .evidence
                        .impact
                        .episodes
                        .get(&node)
                        .is_some_and(|episode| episode.allows(references))
                    && (role != Role::Repository
                        || self
                            .repository_associated_source(&scope, references)
                            .is_ok())
            })
            .map_err(ProposalRejection::Card)
    }

    fn discovery_scope(&self, role: Role, candidate: &Candidate) -> Result<LessonScope, ()> {
        Ok(match role {
            Role::Repository => LessonScope::Repository {
                repository: self.config.repository.clone().ok_or(())?,
                files: candidate.files.clone(),
                folders: candidate.folders.clone(),
                identifiers: candidate.identifiers.clone(),
                keyword_groups: candidate.keyword_groups.clone(),
            },
            Role::Graph => {
                if candidate.repository_specific && self.config.repository.is_none() {
                    return Err(());
                }
                LessonScope::Graph {
                    graph_hash: self.config.graph_hash.to_owned(),
                    node_id: candidate.node_id.clone(),
                    repository: if candidate.repository_specific {
                        self.config.repository.clone()
                    } else {
                        None
                    },
                }
            }
            Role::GraphMaintenance | Role::RepositoryMaintenance => return Err(()),
        })
    }

    fn maintenance(
        &self,
        role: Role,
        decision: MaintenanceDecision,
    ) -> Result<Option<LessonMutation>, ProposalRejection> {
        if self.supplied.is_none() {
            return Err(ProposalRejection::Maintenance);
        }
        let original = self
            .supplied_lessons
            .get(&decision.id)
            .ok_or(ProposalRejection::Maintenance)?;
        if decision
            .legacy_revision
            .is_some_and(|revision| revision != original.revision)
            || !role.accepts_scope(&original.scope)
            || !self.scope_enabled(&original.scope)
        {
            return Err(ProposalRejection::Maintenance);
        }
        if matches!(decision.action.as_str(), "adapt" | "retire")
            && source_bound(&original.scope)
            && !self.source.is_some_and(|source| source.permits(original))
        {
            // Fail this complete specialist, never partially retire a duplicate whose canonical
            // adaptation was deferred (possibly in another maintenance batch).
            return Err(ProposalRejection::SourceAuthority);
        }
        self.maintenance_action(role, original, decision)
    }

    fn maintenance_action(
        &self,
        role: Role,
        original: &Lesson,
        decision: MaintenanceDecision,
    ) -> Result<Option<LessonMutation>, ProposalRejection> {
        match decision.action.as_str() {
            "defer" => Ok(None),
            "keep" => {
                validate_advice(&original.draft()).map_err(ProposalRejection::Card)?;
                self.current_maintenance_evidence(original, &decision)
                    .map_err(|()| ProposalRejection::Maintenance)?;
                Ok(None)
            }
            "retire" => {
                self.maintenance_change_evidence(original, &decision)?;
                Ok(Some(LessonMutation::Delete {
                    id: original.id.clone(),
                    expected_revision: original.revision,
                }))
            }
            "adapt" => self.adaptation(role, original, decision).map(Some),
            _ => Err(ProposalRejection::Maintenance),
        }
    }

    fn maintenance_change_evidence(
        &self,
        original: &Lesson,
        decision: &MaintenanceDecision,
    ) -> Result<(), ProposalRejection> {
        self.references(&decision.references)
            .map_err(|()| ProposalRejection::References)?;
        self.current_maintenance_evidence(original, decision)
            .map_err(|()| ProposalRejection::Maintenance)
    }

    fn adaptation(
        &self,
        role: Role,
        original: &Lesson,
        decision: MaintenanceDecision,
    ) -> Result<LessonMutation, ProposalRejection> {
        self.maintenance_change_evidence(original, &decision)?;
        let mut draft = original.draft();
        draft.title = decision.title;
        draft.recommendation = decision.recommendation;
        if let LessonScope::Repository {
            files,
            folders,
            identifiers,
            keyword_groups,
            ..
        } = &mut draft.scope
        {
            *files = decision.files;
            *folders = decision.folders;
            *identifiers = decision.identifiers;
            *keyword_groups = decision.keyword_groups;
        }
        draft.evidence = LessonEvidence {
            run_id: super::evidence::public_run(&self.request)
                .as_str()
                .to_owned(),
            node_id: role.name().to_owned(),
            references: decision.references,
            costly_recurring_reason: decision.reason,
        };
        draft.scope = canonical_scope(&draft.scope);
        if let Some(source) = self.source {
            source
                .stamp(&mut draft, |references| {
                    self.references(references).is_ok()
                        && self.has_current_source(&original.scope, references)
                })
                .map_err(ProposalRejection::Card)?;
        }
        validate_advice(&draft).map_err(ProposalRejection::Card)?;
        Ok(LessonMutation::Upsert {
            expected_revision: Some(original.revision),
            draft: Box::new(draft),
        })
    }

    fn references(&self, references: &[String]) -> Result<(), ()> {
        if references.is_empty()
            || references.len() > 8
            || !references
                .iter()
                .any(|reference| self.evidence.references.contains(reference))
        {
            return Err(());
        }
        for reference in references {
            self.reference(reference)?;
        }
        Ok(())
    }

    fn current_maintenance_evidence(
        &self,
        original: &Lesson,
        decision: &MaintenanceDecision,
    ) -> Result<(), ()> {
        maintenance_reason(&decision.reason)?;
        if !(1..=8).contains(&decision.references.len()) {
            return Err(());
        }
        if !self.has_current_source(&original.scope, &decision.references) {
            return Err(());
        }
        for reference in &decision.references {
            self.reference(reference)?;
        }
        Ok(())
    }

    fn has_current_source(&self, scope: &LessonScope, references: &[String]) -> bool {
        match scope {
            LessonScope::Repository { .. } => references
                .iter()
                .any(|reference| reference.starts_with("repository:")),
            LessonScope::Graph {
                node_id,
                graph_hash,
                ..
            } => {
                graph_hash == self.config.graph_hash
                    && references
                        .iter()
                        .any(|reference| reference == &format!("graph:{node_id}"))
            }
        }
    }

    fn reference(&self, reference: &str) -> Result<(), ()> {
        if self.evidence.references.contains(reference) {
            return Ok(());
        }
        if let Some(node) = reference.strip_prefix("graph:") {
            let node = openengine_cluster_protocol::NodeName::new(node).map_err(|_| ())?;
            return match self.request.admitted.runtime.nodes().get(&node) {
                Some(crate::native_v2_contract::NodeRuntimeBinding::Agent { .. }) => Ok(()),
                _ => Err(()),
            };
        }
        self.repository_reference(reference)
    }

    fn repository_reference(&self, reference: &str) -> Result<(), ()> {
        self.repository_file(reference).map(|_| ())
    }

    fn repository_file(&self, reference: &str) -> Result<std::fs::File, ()> {
        let relative = reference.strip_prefix("repository:").ok_or(())?;
        if self.source.is_some_and(|source| {
            source.reference().is_some() && !source.permits_file(self.config.workspace, relative)
        }) {
            return Err(());
        }
        super::source_file::open(self.config.workspace, relative).map_err(|_| ())
    }

    fn repository_discovery_source(&self, candidate: &Candidate) -> Result<(), ()> {
        self.repository_associated_source(
            &self.discovery_scope(Role::Repository, candidate)?,
            &candidate.references,
        )
    }

    fn repository_associated_source(
        &self,
        scope: &LessonScope,
        references: &[String],
    ) -> Result<(), ()> {
        let LessonScope::Repository {
            files,
            folders,
            identifiers,
            ..
        } = scope
        else {
            return Err(());
        };
        for reference in references {
            let Some(relative) = reference.strip_prefix("repository:") else {
                continue;
            };
            let file = self.repository_file(reference)?;
            if files.iter().any(|file| file == relative)
                || folders
                    .iter()
                    .any(|folder| std::path::Path::new(relative).starts_with(folder))
                || super::source_file::has_identifier(file, identifiers)
            {
                return Ok(());
            }
        }
        Err(())
    }

    fn scope_enabled(&self, scope: &LessonScope) -> bool {
        let settings = self.request.admitted.runtime.active_memory();
        match scope {
            LessonScope::Repository { .. } => settings.repository,
            LessonScope::Graph { .. } => settings.graph,
        }
    }
}

fn maintenance_reason(reason: &str) -> Result<(), ()> {
    if reason.trim().is_empty() || reason.len() > 512 || reason.chars().any(char::is_control) {
        return Err(());
    }
    Ok(())
}

// Admission-only policy: legacy records stay readable until scoped maintenance adapts them.
fn validate_advice(draft: &LessonDraft) -> Result<(), crate::active_memory::ActiveMemoryError> {
    draft.validate()?;
    let LessonScope::Repository { files, .. } = &draft.scope else {
        return Ok(());
    };
    let mut paths = files.iter().map(String::as_str).chain(
        draft
            .evidence
            .references
            .iter()
            .filter_map(|reference| reference.strip_prefix("repository:")),
    );
    if paths.any(|path| {
        source_position(&draft.title, path) || source_position(&draft.recommendation, path)
    }) {
        return Err(crate::active_memory::ActiveMemoryError::Invalid(
            "source line positions in repository advice; use stable paths and identifiers"
                .to_owned(),
        ));
    }
    Ok(())
}

fn source_position(text: &str, path: &str) -> bool {
    let plain_path = (path.contains('/') && std::path::Path::new(path).extension().is_some())
        .then(|| format!("{path}:"));
    [Some(format!("./{path}:")), plain_path]
        .into_iter()
        .flatten()
        .any(|prefix| {
            text.match_indices(prefix.as_str()).any(|(offset, _)| {
                let before = &text[..offset];
                source_reference_boundary(before)
                    && !non_source_context(before)
                    && text
                        .as_bytes()
                        .get(offset + prefix.len())
                        .is_some_and(u8::is_ascii_digit)
            })
        })
}

fn source_reference_boundary(before: &str) -> bool {
    before
        .chars()
        .next_back()
        .is_none_or(|c| c.is_whitespace() || "([`'\"*".contains(c))
}

fn non_source_context(before: &str) -> bool {
    let token = before
        .rsplit(char::is_whitespace)
        .next()
        .unwrap_or_default();
    let clause = before.rsplit([';', '\n']).next().unwrap_or_default();
    let clause = clause.rsplit_once(". ").map_or(clause, |(_, tail)| tail);
    token.contains("://")
        || clause.split_whitespace().rev().take(4).any(|word| {
            let word = word.trim_matches(|c: char| !c.is_ascii_alphanumeric());
            ["image", "docker", "podman", "tag"]
                .into_iter()
                .any(|kind| word.eq_ignore_ascii_case(kind))
        })
}

fn normalize(value: &str) -> String {
    value
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase()
}

fn canonical_scope(scope: &LessonScope) -> LessonScope {
    let mut scope = scope.clone();
    if let LessonScope::Repository {
        files,
        folders,
        identifiers,
        keyword_groups,
        ..
    } = &mut scope
    {
        files.sort();
        files.dedup();
        folders.sort();
        folders.dedup();
        identifiers.sort();
        identifiers.dedup();
        for group in keyword_groups.iter_mut() {
            group.sort();
            group.dedup();
        }
        keyword_groups.sort();
        keyword_groups.dedup();
    }
    scope
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DiscoveryOutput {
    lessons: Vec<Candidate>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Candidate {
    title: String,
    recommendation: String,
    node_id: String,
    files: Vec<String>,
    folders: Vec<String>,
    identifiers: Vec<String>,
    keyword_groups: Vec<Vec<String>>,
    references: Vec<String>,
    costly_recurring_reason: String,
    repository_specific: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MaintenanceOutput {
    decisions: Vec<MaintenanceDecision>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MaintenanceDecision {
    id: String,
    // Prior initialization response files echoed the revision; preserve their precondition.
    #[serde(default, rename = "revision")]
    legacy_revision: Option<u64>,
    action: String,
    title: String,
    recommendation: String,
    files: Vec<String>,
    folders: Vec<String>,
    identifiers: Vec<String>,
    keyword_groups: Vec<Vec<String>>,
    references: Vec<String>,
    reason: String,
}
