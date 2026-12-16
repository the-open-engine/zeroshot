//! Authoritative feed records are routed using supplied metadata, with no filesystem probes.
use super::schema::{ExternalAgent, Factory, HarnessDescriptor, HarnessDescriptorStyle, SnapshotData};
use crate::agents::{AgentFeedPayload, AgentHistory, LocalTranscriptAgentFeed};

fn repository_key(raw: &str) -> Option<String> {
    let url = url::Url::parse(raw).ok()?;
    let slug = crate::repo::git_tools::normalize_slug(raw, None)?;
    Some(format!(
        "{}:{:?}/{}",
        url.host_str()?.to_ascii_lowercase(),
        url.port(),
        slug.trim_end_matches('/').to_ascii_lowercase()
    ))
}

fn route(agent: &mut ExternalAgent, entries: &[Factory]) {
    let matched = agent
        .attached_to
        .as_ref()
        .and_then(|name| entries.iter().find(|e| &e.factory == name))
        .or_else(|| {
            let url = agent
                .extra
                .get("githubUrl")
                .and_then(serde_json::Value::as_str)
                .or(agent.web_url.as_deref())?;
            let slug = repository_key(url)?;
            entries.iter().find(|e| {
                e.web_url
                    .as_deref()
                    .and_then(repository_key)
                    .is_some_and(|s| s == slug)
            })
        })
        .or_else(|| {
            agent
                .repo_root
                .as_ref()
                .and_then(|root| entries.iter().find(|e| e.repo_root.as_ref() == Some(root)))
        });
    if let Some(entry) = matched {
        agent.attached_to = Some(entry.factory.clone());
    }
}

pub(super) fn local(
    targets: &mut super::targets::Targets,
    options: &super::snapshot::SnapshotOptions,
    publish: &mut dyn FnMut(&[Factory]),
) -> Option<(LocalTranscriptAgentFeed, AgentHistory)> {
    if !options.include_agents {
        targets.complete(0, publish, options.run_feed.as_ref());
        return None;
    }
    let feed = LocalTranscriptAgentFeed {
        config_dir: options.config_dir.clone(),
        entries: targets.entries.clone(),
        configs: targets.configs.clone(),
        unlisted: options.unlisted,
    };
    let history = std::thread::scope(|scope| {
        let scan = scope.spawn(|| feed.load());
        targets.complete(0, publish, options.run_feed.as_ref());
        scan.join().unwrap_or_default()
    });
    feed.promote(&history, &mut targets.entries);
    Some((feed, history))
}

/// Route raw local paths only after both configured and promoted towns have hydrated.
pub(super) fn finish_local(
    local: Option<(LocalTranscriptAgentFeed, AgentHistory)>,
    entries: &mut [Factory],
) -> AgentFeedPayload {
    let Some((feed, history)) = local else {
        return AgentFeedPayload::default();
    };
    let mut payload = feed.finish(history, entries);
    for agent in &payload.timeline {
        if let Some(entry) = entries
            .iter_mut()
            .find(|e| agent.attached_to.as_ref() == Some(&e.factory))
        {
            let at = agent.ended_at.as_ref().or(agent.last_active.as_ref());
            if at > entry.last_agent_activity_at.as_ref() {
                entry.last_agent_activity_at = at.cloned();
            }
        }
    }
    payload.timeline.truncate(crate::agents::TIMELINE_SESSIONS);
    payload
}

pub(super) fn merge(data: &mut SnapshotData, mut payload: AgentFeedPayload) {
    for identity in payload.harnesses {
        let Some(id) = identity.harness.as_ref() else {
            continue;
        };
        if let Some(style) = &identity.harness_style {
            let descriptor = HarnessDescriptor {
                id: id.clone(),
                name: style.name.clone(),
                label: identity.label.clone().unwrap_or_else(|| style.name.clone()),
                style: HarnessDescriptorStyle {
                    color: style.color.clone(),
                    cloak: style.cloak.clone(),
                    glow: style.glow.clone(),
                    extra: style.extra.clone(),
                },
                extra: identity.extra.clone(),
                ..Default::default()
            };
            let descriptors = data.harnesses.get_or_insert_with(Vec::new);
            if let Some(slot) = descriptors.iter_mut().find(|d| d.id == *id) {
                slot.name = descriptor.name;
                slot.label = descriptor.label;
                slot.style = descriptor.style;
                slot.extra.extend(descriptor.extra);
            } else {
                descriptors.push(descriptor);
            }
        } else if let Some(slot) = data.harnesses.iter_mut().flatten().find(|d| d.id == *id) {
            if let Some(label) = &identity.label {
                slot.label.clone_from(label);
            }
            slot.extra.extend(identity.extra);
        } else {
            // Match the player's existing palette for an unknown harness.
            let label = identity.label.clone().unwrap_or_else(|| id.clone());
            data.harnesses
                .get_or_insert_with(Vec::new)
                .push(HarnessDescriptor {
                    id: id.clone(),
                    name: label.clone(),
                    label,
                    style: HarnessDescriptorStyle {
                        color: "#5f7285".into(),
                        cloak: "#425261".into(),
                        glow: "rgba(95,114,133,.24)".into(),
                        ..Default::default()
                    },
                    extra: identity.extra.clone(),
                    ..Default::default()
                });
        }
        for agent in payload
            .agents
            .iter_mut()
            .chain(&mut payload.timeline)
            .filter(|a| a.harness.as_ref() == Some(id))
        {
            if agent.label.is_none() {
                agent.label.clone_from(&identity.label);
            }
            if agent.harness_style.is_none() {
                agent.harness_style.clone_from(&identity.harness_style);
            }
            if agent.harness_style_trail.is_none() {
                agent
                    .harness_style_trail
                    .clone_from(&identity.harness_style_trail);
            }
        }
    }
    merge_rows(&mut data.external_agents, payload.agents, &data.factories);
    merge_rows(
        &mut data.external_agent_timeline,
        payload.timeline,
        &data.factories,
    );
}

fn merge_rows(rows: &mut Vec<ExternalAgent>, supplied: Vec<ExternalAgent>, entries: &[Factory]) {
    for mut agent in supplied {
        route(&mut agent, entries);
        if let Some(slot) = rows.iter_mut().find(|r| r.id == agent.id) {
            *slot = agent;
        } else {
            rows.push(agent);
        }
    }
}
