//! Parallel specialist review of a pull request, verified findings, and one published report.
use openengine_cluster_protocol::InputBinding;

use super::*;

const TRIAGE: &str = "triage";
const FINALIZE_UNIT: &str = "finalize_unit";
const FINALIZE_REST: &str = "finalize_rest";
const REPORT: &str = "report";
const SUMMARY: &str = "summary";
const UNITS: &str = "units";
const FINDINGS: &str = "findings";
const UNIT_FINAL: &str = "unitFinal";
const REST_FINAL: &str = "restFinal";
/// Triage is asked for at most six units; maps run eight unit bodies concurrently and queue more.
const MAX_UNITS: u64 = 8;

/// Compose fixed instruction fragments at compile time.
macro_rules! prompt {
    ($($part:literal),+ $(,)?) => {
        concat!($(include_str!(concat!("code_review/", $part, ".md")), "\n\n",)+)
    };
}

type Reviewer = (&'static str, &'static str);

/// Both templates use the same graph, runtime and delivery. Only the instructions and
/// the allowed severity labels differ.
pub(super) struct Review {
    severities: [&'static str; 3],
    broad: &'static str,
    design: &'static str,
    contracts: &'static str,
    claims: &'static str,
    finalize_unit: &'static str,
    finalize_rest: &'static str,
    report: &'static str,
}

impl Review {
    fn units(&self) -> [Reviewer; 3] {
        [
            ("unit_broad_a", self.broad),
            ("unit_broad_b", self.broad),
            ("unit_design", self.design),
        ]
    }

    fn hunters(&self) -> [Reviewer; 2] {
        [
            ("hunt_contracts", self.contracts),
            ("hunt_claims", self.claims),
        ]
    }
}

pub(super) const STANDARD: Review = Review {
    severities: ["high", "medium", "low"],
    broad: prompt!("intro", "standards", "unit_review", "reporting", "severity"),
    design: prompt!("intro", "unit_design", "reporting", "severity"),
    contracts: prompt!("intro", "hunt_contracts", "hunt", "reporting", "severity"),
    claims: prompt!(
        "intro",
        "hunt_claims",
        "claim_criteria",
        "hunt",
        "reporting",
        "severity"
    ),
    finalize_unit: prompt!("intro", "finalize", "finalize_steps", "severity"),
    finalize_rest: prompt!("intro", "finalize_rest", "finalize_steps", "severity"),
    report: prompt!("report"),
};

pub(super) const FOCUSED: Review = Review {
    severities: ["critical", "high", "medium"],
    broad: prompt!(
        "intro",
        "focused/standards",
        "focused/unit_review",
        "reporting",
        "focused/severity"
    ),
    design: prompt!(
        "intro",
        "focused/unit_design",
        "reporting",
        "focused/severity"
    ),
    contracts: prompt!(
        "intro",
        "hunt_contracts",
        "focused/hunt",
        "reporting",
        "focused/severity"
    ),
    claims: prompt!(
        "intro",
        "hunt_claims",
        "focused/claim_criteria",
        "focused/hunt",
        "reporting",
        "focused/severity"
    ),
    finalize_unit: prompt!(
        "intro",
        "finalize",
        "focused/finalize_steps",
        "focused/severity"
    ),
    finalize_rest: prompt!(
        "intro",
        "finalize_rest",
        "focused/finalize_steps",
        "focused/severity"
    ),
    report: prompt!("focused/report"),
};

fn findings_type(review: &Review) -> Result<PayloadType, BuiltinTemplateError> {
    let severity = PayloadType::Enum {
        values: enum_labels(&review.severities)?,
    };
    Ok(array(record_type(vec![
        ("file", PayloadType::String, true),
        ("startLine", PayloadType::Integer, true),
        ("endLine", PayloadType::Integer, true),
        ("severity", severity, true),
        ("title", PayloadType::String, true),
        ("body", PayloadType::String, true),
    ])?))
}

fn unit_type() -> Result<PayloadType, BuiltinTemplateError> {
    record_type(vec![
        ("name", PayloadType::String, true),
        ("files", array(PayloadType::String), true),
        ("focus", PayloadType::String, true),
    ])
}

/// State field holding a reviewer's findings: `unit_broad_a` becomes `unitBroadAFindings`.
fn findings_field(node: &str) -> String {
    let mut field = String::new();
    for (index, part) in node.split('_').enumerate() {
        let mut chars = part.chars();
        if index > 0 {
            field.extend(chars.next().map(|first| first.to_ascii_uppercase()));
        }
        field.extend(chars);
    }
    field + "Findings"
}

/// Every reviewer's findings, as the finalizers read them.
fn reviewer_findings(review: &Review) -> Result<Vec<(String, PayloadType)>, BuiltinTemplateError> {
    let findings = findings_type(review)?;
    let units = review
        .units()
        .into_iter()
        .map(|(node, _)| (findings_field(node), array(findings.clone())));
    let hunters = review
        .hunters()
        .into_iter()
        .map(|(node, _)| (findings_field(node), findings.clone()));
    Ok(units.chain(hunters).collect())
}

fn state_type(
    review: &Review,
    input: &PayloadType,
    delivery: TemplateDelivery,
) -> Result<(PayloadType, PayloadType), BuiltinTemplateError> {
    let (state, result) = super::review::review_state(input, delivery)?;
    let mut fields = record_fields(state)?;
    let findings = findings_type(review)?;
    let derived = [
        (SUMMARY.to_owned(), PayloadType::String),
        (UNITS.to_owned(), array(unit_type()?)),
        (UNIT_FINAL.to_owned(), array(findings.clone())),
        (REST_FINAL.to_owned(), findings),
    ];
    // Every derived field is required and starts at its type's empty value.
    for (name, value_type) in derived.into_iter().chain(reviewer_findings(review)?) {
        fields.insert(field_name(&name)?, required(value_type));
    }
    Ok((PayloadType::Record { fields }, result))
}

fn from_state(name: &str) -> Result<DataSelector, BuiltinTemplateError> {
    Ok(DataSelector::State {
        path: field_path(name)?,
    })
}

fn from_unit(name: &str) -> Result<DataSelector, BuiltinTemplateError> {
    Ok(DataSelector::Item {
        path: field_path(name)?,
    })
}

/// A read-only agent with the review input, the optional caller instructions and `extra` fields.
/// Each `(field, type, state field)` output is written to state.
fn agent(
    name: &str,
    instructions_text: &str,
    extra: Vec<(String, PayloadType, DataSelector)>,
    outputs: Vec<(&str, PayloadType, &str)>,
) -> Result<GraphNode, BuiltinTemplateError> {
    let output = record_type(
        outputs
            .iter()
            .map(|(field, value_type, _)| (*field, value_type.clone(), true))
            .collect(),
    )?;
    let write_bindings = outputs
        .iter()
        .map(|(field, _, target)| output_write(name, field, target))
        .collect::<Result<_, _>>()?;
    let mut input_bindings = super::pr_review::bindings(&[])?;
    for (target, _, value) in &extra {
        input_bindings.push(InputBinding {
            target: field_path(target)?,
            value: value.clone(),
        });
    }
    let input = super::pr_review::agent_input(
        extra
            .iter()
            .map(|(target, value_type, _)| (target.as_str(), value_type.clone(), true))
            .collect(),
    )?;
    Ok(GraphNode::Verifier(VerifierNode {
        launch: None,
        artifacts: Default::default(),
        name: node_name(name)?,
        worker: worker_ref(&format!(
            "builtin.agent.code-review-{}@1",
            name.replace('_', "-")
        ))?,
        instructions: Some(instructions(instructions_text)?),
        input,
        output,
        input_bindings,
        write_bindings,
        timeout_ms: None,
        attempts: positive(MAX_AGENT_VERIFIER_ATTEMPTS)?,
        signals: BTreeMap::new(),
        diagnostic: PayloadType::Null,
    }))
}

fn findings_agent(
    review: &Review,
    (name, instructions_text): Reviewer,
    extra: Vec<(String, PayloadType, DataSelector)>,
    target: &str,
) -> Result<GraphNode, BuiltinTemplateError> {
    agent(
        name,
        instructions_text,
        extra,
        vec![(FINDINGS, findings_type(review)?, target)],
    )
}

fn triage() -> Result<GraphNode, BuiltinTemplateError> {
    agent(
        TRIAGE,
        prompt!("intro", "triage"),
        Vec::new(),
        vec![
            (SUMMARY, PayloadType::String, SUMMARY),
            (UNITS, array(unit_type()?), UNITS),
        ],
    )
}

fn summary_input() -> Result<(String, PayloadType, DataSelector), BuiltinTemplateError> {
    Ok((
        SUMMARY.to_owned(),
        PayloadType::String,
        from_state(SUMMARY)?,
    ))
}

fn units_input() -> Result<(String, PayloadType, DataSelector), BuiltinTemplateError> {
    Ok((UNITS.to_owned(), array(unit_type()?), from_state(UNITS)?))
}

fn unit_inputs(
    with_focus: bool,
) -> Result<Vec<(String, PayloadType, DataSelector)>, BuiltinTemplateError> {
    let mut inputs = vec![
        summary_input()?,
        (
            "unitName".to_owned(),
            PayloadType::String,
            from_unit("name")?,
        ),
        (
            "unitFiles".to_owned(),
            array(PayloadType::String),
            from_unit("files")?,
        ),
    ];
    if with_focus {
        inputs.push((
            "unitFocus".to_owned(),
            PayloadType::String,
            from_unit("focus")?,
        ));
    }
    Ok(inputs)
}

fn findings_inputs(
    review: &Review,
) -> Result<Vec<(String, PayloadType, DataSelector)>, BuiltinTemplateError> {
    reviewer_findings(review)?
        .into_iter()
        .map(|(name, value_type)| {
            let value = from_state(&name)?;
            Ok((name, value_type, value))
        })
        .collect()
}

fn unit_map(
    name: &str,
    state: &PayloadType,
    body: GraphNode,
    promoted: &str,
) -> Result<GraphNode, BuiltinTemplateError> {
    Ok(GraphNode::Map(MapNode {
        name: node_name(name)?,
        state: state.clone(),
        over: from_state(UNITS)?,
        body: Box::new(body),
        max_items: positive(MAX_UNITS)?,
        promoted_state_paths: vec![field_path(promoted)?],
    }))
}

/// The map for a unit reviewer: `unit_design` runs in `units_design`.
fn map_name(node: &str) -> String {
    format!("units{}", node.trim_start_matches("unit"))
}

fn parallel(
    name: &str,
    state: &PayloadType,
    branches: Vec<GraphNode>,
    promoted: &[String],
) -> Result<GraphNode, BuiltinTemplateError> {
    Ok(GraphNode::Par(ParNode {
        name: node_name(name)?,
        state: state.clone(),
        branches: non_empty(branches)?,
        promoted_state_paths: promoted
            .iter()
            .map(|path| field_path(path))
            .collect::<Result<_, _>>()?,
        join: Join::All {},
    }))
}

fn discover(review: &Review, state: &PayloadType) -> Result<GraphNode, BuiltinTemplateError> {
    let mut branches = Vec::new();
    for (node, instructions_text) in review.units() {
        let target = findings_field(node);
        let reviewer = findings_agent(
            review,
            (node, instructions_text),
            unit_inputs(true)?,
            &target,
        )?;
        branches.push(unit_map(&map_name(node), state, reviewer, &target)?);
    }
    for (node, text) in review.hunters() {
        let inputs = vec![summary_input()?, units_input()?];
        branches.push(findings_agent(
            review,
            (node, text),
            inputs,
            &findings_field(node),
        )?);
    }
    let promoted = reviewer_findings(review)?
        .into_iter()
        .map(|(name, _)| name)
        .collect::<Vec<_>>();
    parallel("discover", state, branches, &promoted)
}

fn finalize(review: &Review, state: &PayloadType) -> Result<GraphNode, BuiltinTemplateError> {
    let mut unit_fields = unit_inputs(false)?;
    unit_fields.extend(findings_inputs(review)?);
    let finalize_unit = findings_agent(
        review,
        (FINALIZE_UNIT, review.finalize_unit),
        unit_fields,
        UNIT_FINAL,
    )?;
    let mut rest_inputs = vec![summary_input()?, units_input()?];
    rest_inputs.extend(findings_inputs(review)?);
    let finalize_rest = findings_agent(
        review,
        (FINALIZE_REST, review.finalize_rest),
        rest_inputs,
        REST_FINAL,
    )?;
    parallel(
        "finalize",
        state,
        vec![
            unit_map("finalize_units", state, finalize_unit, UNIT_FINAL)?,
            finalize_rest,
        ],
        &[UNIT_FINAL.to_owned(), REST_FINAL.to_owned()],
    )
}

fn report(review: &Review) -> Result<GraphNode, BuiltinTemplateError> {
    let findings = findings_type(review)?;
    agent(
        REPORT,
        review.report,
        vec![
            (
                UNIT_FINAL.to_owned(),
                array(findings.clone()),
                from_state(UNIT_FINAL)?,
            ),
            (REST_FINAL.to_owned(), findings, from_state(REST_FINAL)?),
        ],
        vec![("body", PayloadType::String, "body")],
    )
}

/// A failed item in the complete mapped input.
fn map_failed(map: &str, body: &str) -> Result<(String, Guard), BuiltinTemplateError> {
    Ok((
        map.to_owned(),
        Guard::KOfMap {
            count: positive(1)?,
            value: error_selector(body)?,
            labels: worker_error_labels()?,
        },
    ))
}

fn agent_failed(node: &str) -> Result<(String, Guard), BuiltinTemplateError> {
    Ok((node.to_owned(), executable_error_guard(node)?))
}

/// Continue only when `when` does not hold; otherwise fail before anything is published.
fn unless_failed(
    name: &str,
    when: Guard,
    state: &PayloadType,
    continuation: GraphNode,
) -> Result<GraphNode, BuiltinTemplateError> {
    choice(
        &format!("{name}_result"),
        state.clone(),
        vec![ChoiceBranch {
            when,
            node: fail(&format!("{name}_failed"), &format!("{name}_failed"))?,
        }],
        Some(continuation),
    )
}

/// One choice per check keeps each guard's control space small enough to verify.
fn unless_any_failed(
    checks: Vec<(String, Guard)>,
    state: &PayloadType,
    continuation: GraphNode,
) -> Result<GraphNode, BuiltinTemplateError> {
    checks
        .into_iter()
        .rev()
        .try_fold(continuation, |next, (name, when)| {
            unless_failed(&name, when, state, next)
        })
}

pub(super) fn code_review_graph(
    review: &Review,
    delivery: TemplateDelivery,
) -> Result<GraphSpec, BuiltinTemplateError> {
    let input = super::pr_review::input_type()?;
    let (state, result) = state_type(review, &input, delivery)?;
    let completed = sequence(
        "review_completed",
        state.clone(),
        super::review::review_continuation(&state, &result, delivery)?,
        Vec::new(),
    )?;
    let reported = sequence(
        "reported",
        state.clone(),
        vec![
            report(review)?,
            unless_any_failed(vec![agent_failed(REPORT)?], &state, completed)?,
        ],
        Vec::new(),
    )?;
    let finalize_checks = vec![
        map_failed("finalize_units", FINALIZE_UNIT)?,
        agent_failed(FINALIZE_REST)?,
    ];
    let finalized = sequence(
        "finalized",
        state.clone(),
        vec![
            finalize(review, &state)?,
            unless_any_failed(finalize_checks, &state, reported)?,
        ],
        Vec::new(),
    )?;
    let mut review_checks = Vec::new();
    for (node, _) in review.units() {
        review_checks.push(map_failed(&map_name(node), node)?);
    }
    for (node, _) in review.hunters() {
        review_checks.push(agent_failed(node)?);
    }
    let reviewed = sequence(
        "reviewed",
        state.clone(),
        vec![
            discover(review, &state)?,
            unless_any_failed(review_checks, &state, finalized)?,
        ],
        Vec::new(),
    )?;
    graph(
        input,
        sequence(
            "run",
            state.clone(),
            vec![
                triage()?,
                unless_any_failed(vec![agent_failed(TRIAGE)?], &state, reviewed)?,
            ],
            Vec::new(),
        )?,
    )
}

#[cfg(test)]
#[path = "code_review/tests.rs"]
mod tests;
