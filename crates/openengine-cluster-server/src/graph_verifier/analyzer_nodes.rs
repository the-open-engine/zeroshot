use super::*;

impl<'a> Analyzer<'a> {
    pub(super) fn validate_node(
        &mut self,
        node: &GraphNode,
        context: NodeValidationContext<'_>,
    ) -> Effects {
        let path = self.node_path(node.name());
        let located = LocatedNodeValidationContext {
            node: context,
            path,
        };
        self.validate_group_state(node, &located);
        let effects = match node {
            GraphNode::Step(step) => self.validate_step(step, &located),
            GraphNode::Verifier(verifier) => self.validate_verifier(verifier, &located),
            GraphNode::Seq(group) => self.validate_seq(group, &located),
            GraphNode::Choice(group) => self.validate_choice_node(group, &located),
            GraphNode::Par(group) => self.validate_par(group, &located),
            GraphNode::Loop(group) => self.validate_loop(group, &located),
            GraphNode::Map(group) => self.validate_map(group, &located),
            GraphNode::Profile(profile) => self.validate_profile_node(profile, &located),
            GraphNode::Succeed(_) | GraphNode::Fail(_) => {
                self.validate_terminal_node(node, &located)
            }
        };
        self.node_completion
            .insert(node.name().clone(), effects.completion.clone());
        self.node_fallthrough
            .insert(node_identity(node), effects.falls_through);
        effects
    }

    pub(super) fn validate_step(
        &mut self,
        step: &StepNode,
        context: &LocatedNodeValidationContext<'_>,
    ) -> Effects {
        self.validate_executable(ExecutableValidationContext {
            name: &step.name,
            input: &step.input,
            output: &step.output,
            input_bindings: &step.input_bindings,
            write_bindings: &step.write_bindings,
            node: context.node,
            path: &context.path,
        })
    }

    pub(super) fn validate_verifier(
        &mut self,
        verifier: &VerifierNode,
        context: &LocatedNodeValidationContext<'_>,
    ) -> Effects {
        self.validate_artifacts(&verifier.artifacts, context);
        if !verifier.artifacts.is_empty() && verifier.worker.as_str() != "builtin.request.ask@1" {
            emit_diagnostic!(
                self,
                GraphDiagnosticCode::InvalidGraphShape,
                "only request verifiers may declare artifacts",
                with_field(&context.path, "artifacts"),
                Vec::new()
            );
        }
        self.validate_executable(ExecutableValidationContext {
            name: &verifier.name,
            input: &verifier.input,
            output: &verifier.output,
            input_bindings: &verifier.input_bindings,
            write_bindings: &verifier.write_bindings,
            node: context.node,
            path: &context.path,
        })
    }

    fn validate_profile_node(
        &mut self,
        profile: &ProfileNode,
        context: &LocatedNodeValidationContext<'_>,
    ) -> Effects {
        let (Some(body), Some(initial_input)) = (&profile.body, &profile.initial_input) else {
            return Effects::default();
        };
        if !profile_input_matches(initial_input, context.node) {
            emit_diagnostic!(
                self,
                GraphDiagnosticCode::SchemaSafety,
                "caller state cannot supply the profile's initialInput",
                with_field(&context.path, "initialInput"),
                vec![profile.name.clone()],
            );
        }
        self.validate_scope(body, initial_input);
        let outputs = profile_completion_outputs(body);
        let writes = self.validate_profile_writes(profile, &outputs, context);
        if outputs.is_empty() {
            return terminal_effects(&profile.name, context.node.incoming);
        }
        Effects {
            definite_nodes: BTreeSet::from([profile.name.clone()]),
            definite_writes: writes.clone(),
            possible_write_types: writes
                .iter()
                .map(|(path, write)| (path.clone(), vec![write.value_type.clone()]))
                .collect(),
            possible_writes: writes,
            exit_failed: context.node.incoming.failed.clone(),
            falls_through: true,
            completion: CompletionPredicate::Always,
            ..Effects::default()
        }
    }

    fn validate_profile_writes(
        &mut self,
        profile: &ProfileNode,
        outputs: &[&PayloadType],
        context: &LocatedNodeValidationContext<'_>,
    ) -> Writes {
        for (index, binding) in profile.write_bindings.iter().enumerate() {
            let path = indexed_field_path(&context.path, "writeBindings", index);
            if binding.value.node != profile.name || binding.value.channel != NodeOutputChannel::Out
            {
                emit_diagnostic!(
                    self,
                    GraphDiagnosticCode::SchemaSafety,
                    "profile result bindings must select this profile's out channel",
                    with_field(&path, "value"),
                    vec![profile.name.clone()]
                );
            }
            if outputs.is_empty()
                || outputs.iter().any(|output| {
                    !selected_output_path(output, &binding.value.path)
                        .is_some_and(|selected| selected.definitely_present)
                })
            {
                emit_diagnostic!(
                    self,
                    GraphDiagnosticCode::SchemaSafety,
                    "profile result field must be required on every successful completion",
                    with_field(&path, "value"),
                    vec![profile.name.clone()]
                );
            }
        }
        let mut alternatives = Vec::new();
        for output in outputs {
            let writes = self.validate_write_bindings(
                &profile.write_bindings,
                &WriteBindingsValidationContext {
                    name: &profile.name,
                    output,
                    incoming: context.node.incoming,
                    state: context.node.state,
                    map_index_targets: context.node.map_index_targets,
                    path: &context.path,
                },
            );
            alternatives.push(Effects {
                definite_writes: writes,
                falls_through: true,
                completion: CompletionPredicate::Always,
                ..Effects::default()
            });
        }
        let mut writes = merge_alternatives(&alternatives).definite_writes;
        // Incomparable result refinements can still fit the same declared state type.
        for binding in &profile.write_bindings {
            if writes.contains_key(&binding.target) {
                continue;
            }
            let target = context
                .node
                .map_index_targets
                .and_then(|targets| targets.get(&binding.target))
                .or_else(|| path_type(context.node.state, &binding.target));
            if let Some(target) = target {
                writes.insert(
                    binding.target.clone(),
                    WriteFact {
                        value_type: target.clone(),
                        guaranteed_paths: guaranteed_write_paths(&binding.target, target, true),
                    },
                );
            }
        }
        writes
    }

    fn validate_terminal_node(
        &mut self,
        node: &GraphNode,
        context: &LocatedNodeValidationContext<'_>,
    ) -> Effects {
        if let GraphNode::Succeed(terminal) = node {
            self.validate_artifacts(&terminal.artifacts, context);
            self.validate_input_bindings(
                &terminal.bindings,
                InputBindingsValidationContext {
                    target_payload: &terminal.output,
                    node: context.node,
                    node_path: &context.path,
                    field: "bindings",
                    target_field: "output",
                },
            );
        }
        terminal_effects(node.name(), context.node.incoming)
    }

    fn validate_artifacts(
        &mut self,
        artifacts: &BTreeMap<FieldName, openengine_cluster_protocol::ArtifactPath>,
        context: &LocatedNodeValidationContext<'_>,
    ) {
        for (name, source) in artifacts {
            let path = with_field(&with_field(&context.path, "artifacts"), name.as_str());
            let valid = match source {
                openengine_cluster_protocol::ArtifactPath::Literal { path } => {
                    PayloadType::Filepath
                        .validate_value(&serde_json::Value::String(path.clone()))
                        .is_ok()
                }
                openengine_cluster_protocol::ArtifactPath::Binding { value } => self
                    .validate_data_selector(value, context.node, &path)
                    .is_none_or(|source| source == PayloadType::Filepath),
            };
            if !valid {
                emit_diagnostic!(
                    self,
                    GraphDiagnosticCode::SchemaSafety,
                    "artifact requires a nonempty literal path or a filepath binding",
                    path,
                    Vec::new()
                );
            }
        }
    }

    pub(super) fn validate_group_state(
        &mut self,
        node: &GraphNode,
        context: &LocatedNodeValidationContext<'_>,
    ) {
        if node.state().is_some_and(|state| {
            !is_subtype_with_definitions(context.node.state, state, &context.node.incoming.defined)
        }) {
            emit_diagnostic!(
                self,
                GraphDiagnosticCode::SchemaSafety,
                "incoming state is not a subtype of the group's declared state",
                with_field(&context.path, "state"),
                vec![node.name().clone()],
            );
        }
    }

    pub(super) fn validate_seq(
        &mut self,
        group: &SeqNode,
        context: &LocatedNodeValidationContext<'_>,
    ) -> Effects {
        let mut flow = context.node.incoming.clone();
        let mut effects = Effects::default();
        let mut falls_through = true;
        let mut completion = CompletionPredicate::Always;
        for child in group.children.as_slice() {
            let child_effects = self.validate_node(
                child,
                NodeValidationContext {
                    incoming: &flow,
                    state: &group.state,
                    ..context.node
                },
            );
            self.invalidate_choice_writes(&mut flow.outcome_writes, &child_effects.possible_writes);
            self.invalidate_choice_writes(
                &mut effects.outcome_writes,
                &child_effects.possible_writes,
            );
            if falls_through {
                flow.apply_effects(&child_effects);
            }
            completion = CompletionPredicate::all([completion, child_effects.completion.clone()]);
            falls_through = falls_through
                && child_effects.falls_through
                && self
                    .completion_is_satisfiable(&completion, &context.path)
                    .unwrap_or(true);
            effects
                .definite_nodes
                .extend(child_effects.definite_nodes.clone());
            compose_writes(&mut effects.definite_writes, &child_effects.definite_writes);
            effects
                .possible_writes
                .extend(child_effects.possible_writes);
            merge_possible_write_types(
                &mut effects.possible_write_types,
                &child_effects.possible_write_types,
            );
            merge_outcome_writes(
                &mut effects.outcome_writes,
                &mut effects.outcome_order,
                &child_effects.outcome_writes,
                &child_effects.outcome_order,
            );
            merge_parallel_definition_effects(
                &mut effects.parallel_definition_effects,
                &child_effects.definite_writes,
                &child_effects.parallel_definition_effects,
            );
            effects
                .unavailable_nodes
                .extend(child_effects.unavailable_nodes.clone());
            merge_conditional_nodes(
                &mut effects.conditional_nodes,
                &child_effects.conditional_nodes,
            );
            if falls_through {
                effects.resolve_successful_writes(&flow.failed);
            }
        }
        effects.exit_failed = flow.failed;
        effects.falls_through = falls_through;
        effects.completion = completion;
        effects.definite_nodes.insert(group.name.clone());
        self.restrict_promotions(PromotionValidationContext {
            group_state: &group.state,
            enclosing_state: context.node.state,
            promoted: &group.promoted_state_paths,
            effects: &mut effects,
            path: &context.path,
            rule: PromotionRule::Definite,
            target_overrides: context.node.map_index_targets,
        });
        effects
    }

    pub(super) fn validate_choice_node(
        &mut self,
        group: &ChoiceNode,
        context: &LocatedNodeValidationContext<'_>,
    ) -> Effects {
        let control = self.validate_choice(group, context.node.incoming, &context.path);
        self.choice_reachability
            .insert(group.name.clone(), control.reachability());
        let mut alternatives = self.validate_choice_branches(group, context, &control);
        match &group.otherwise {
            Some(otherwise) if control.otherwise_reachable => {
                let mut otherwise_flow = context.node.incoming.clone();
                control.otherwise.apply(&mut otherwise_flow);
                let mut effects = self.validate_node(
                    otherwise,
                    NodeValidationContext {
                        incoming: &otherwise_flow,
                        state: &group.state,
                        ..context.node
                    },
                );
                self.restrict_completion(
                    &mut effects,
                    control.otherwise_completion.clone(),
                    &context.path,
                );
                effects
                    .unavailable_nodes
                    .extend(otherwise_flow.unavailable.clone());
                alternatives.push(effects);
            }
            _ if !control.exhaustive => {
                alternatives.push(Effects {
                    unavailable_nodes: context.node.incoming.unavailable.clone(),
                    exit_failed: context.node.incoming.failed.clone(),
                    falls_through: true,
                    completion: control.otherwise_completion.clone(),
                    ..Effects::default()
                });
            }
            _ => {}
        }
        let mut effects = merge_alternatives(&alternatives);
        self.correlate_choice_writes(group, &alternatives, &mut effects);
        effects.definite_nodes.insert(group.name.clone());
        self.restrict_promotions(PromotionValidationContext {
            group_state: &group.state,
            enclosing_state: context.node.state,
            promoted: &group.promoted_state_paths,
            effects: &mut effects,
            path: &context.path,
            rule: PromotionRule::EveryAlternative,
            target_overrides: context.node.map_index_targets,
        });
        effects
    }

    fn validate_choice_branches(
        &mut self,
        group: &ChoiceNode,
        context: &LocatedNodeValidationContext<'_>,
        control: &ChoiceControl,
    ) -> Vec<Effects> {
        let mut alternatives = Vec::new();
        for (((branch, reachable), refinement), completion) in group
            .branches
            .as_slice()
            .iter()
            .zip(&control.branch_reachable)
            .zip(&control.branches)
            .zip(&control.branch_completion)
        {
            if !*reachable {
                continue;
            }
            let mut branch_flow = context.node.incoming.clone();
            refinement.apply(&mut branch_flow);
            let mut effects = self.validate_node(
                &branch.node,
                NodeValidationContext {
                    incoming: &branch_flow,
                    state: &group.state,
                    ..context.node
                },
            );
            self.restrict_completion(&mut effects, completion.clone(), &context.path);
            effects
                .unavailable_nodes
                .extend(branch_flow.unavailable.clone());
            alternatives.push(effects);
        }
        alternatives
    }

    pub(super) fn validate_loop(
        &mut self,
        group: &LoopNode,
        context: &LocatedNodeValidationContext<'_>,
    ) -> Effects {
        self.validate_loop_limit_input(group, &context.path);
        let mut effects = self.validate_node(
            &group.body,
            NodeValidationContext {
                incoming: context.node.incoming,
                state: &group.state,
                ..context.node
            },
        );
        self.validate_loop_exit(group, context, &effects);
        effects.definite_nodes.insert(group.name.clone());
        self.restrict_promotions(PromotionValidationContext {
            group_state: &group.state,
            enclosing_state: context.node.state,
            promoted: &group.promoted_state_paths,
            effects: &mut effects,
            path: &context.path,
            rule: PromotionRule::Definite,
            target_overrides: context.node.map_index_targets,
        });
        effects
    }

    fn validate_loop_limit_input(&mut self, group: &LoopNode, path: &[DiagnosticPathSegment]) {
        let Some(input_path) = &group.max_iterations_input else {
            return;
        };
        let run_input_type = path_type(&self.graph.initial_input, input_path);
        let message = if run_input_type != Some(&PayloadType::Integer) {
            "maxIterationsInput must select an integer in initialInput"
        } else if self
            .profile_initial_input(&group.name)
            .is_some_and(|input| path_type(input, input_path) != Some(&PayloadType::Integer))
        {
            "maxIterationsInput must also select an integer in the enclosing profile's initialInput"
        } else {
            return;
        };
        emit_diagnostic!(
            self,
            GraphDiagnosticCode::SchemaSafety,
            message,
            with_field(path, "maxIterationsInput"),
            vec![group.name.clone()],
        );
    }

    fn profile_initial_input(&self, name: &NodeName) -> Option<&PayloadType> {
        let info = self.nodes.get(name)?;
        let DiagnosticPathSegment::Node { name: call } =
            info.path.get(info.scope_start.checked_sub(1)?)?
        else {
            return None;
        };
        let GraphNode::Profile(profile) = self.nodes.get(call)?.node else {
            return None;
        };
        profile.initial_input.as_ref()
    }

    pub(super) fn validate_loop_exit(
        &mut self,
        group: &LoopNode,
        context: &LocatedNodeValidationContext<'_>,
        body: &Effects,
    ) {
        let Some(until) = &group.until else {
            return;
        };
        let mut available = context.node.incoming.available.clone();
        available.extend(body.definite_nodes.clone());
        let until_path = with_field(&context.path, "until");
        let valid = self.validate_guard(
            until,
            &available,
            GuardValidationContext {
                path: &until_path,
                code: GraphDiagnosticCode::LoopExitSatisfiability,
            },
        );
        for selector in guard_selectors(until) {
            let guaranteed = body.definite_nodes.contains(&selector.name)
                && self.nodes.get(&selector.name).is_some_and(|info| {
                    matches!(info.node, GraphNode::Verifier(_))
                        || (matches!(info.node, GraphNode::Step(_))
                            && selector.source == ControlSource::Error)
                });
            if !guaranteed {
                emit_diagnostic!(
                    self,
                    GraphDiagnosticCode::LoopExitSatisfiability,
                    format!(
                        "loop exit selector {} must select a verifier or a step error guaranteed in every iteration",
                        selector.name
                    ),
                    until_path.clone(),
                    vec![selector.name.clone(), group.name.clone()],
                );
            }
        }
        if valid && !self.guard_has_satisfying_assignment(until, &until_path) {
            emit_diagnostic!(
                self,
                GraphDiagnosticCode::LoopExitSatisfiability,
                "loop exit guard is unsatisfiable",
                until_path,
                vec![group.name.clone()],
            );
        }
    }
}

fn profile_input_matches(initial_input: &PayloadType, caller: NodeValidationContext<'_>) -> bool {
    if matches!(initial_input, PayloadType::Null) {
        return true;
    }
    is_subtype_with_definitions(caller.state, initial_input, &caller.incoming.defined)
        && caller.map_index_targets.is_none_or(|targets| {
            targets.iter().all(|(path, indexed_type)| {
                // An enclosing map can replace its collection with an item-local write.
                path_type(initial_input, path)
                    .is_none_or(|expected| indexed_type.is_subtype_of(expected))
            })
        })
}
