use super::*;

mod state;
use state::*;

mod map;

#[derive(Clone, Copy)]
enum ParallelControlResult {
    Reached,
    NoSatisfier,
}

struct GroupEvaluation<'a, G> {
    group: &'a G,
    context: &'a Context,
    traversal: Traversal<'a>,
}

impl Engine<'_> {
    pub(super) fn eval_choice(
        &mut self,
        group: &ChoiceNode,
        context: &mut Context,
        traversal: Traversal<'_>,
    ) -> Result<Status, ReducerError> {
        let mut local = context.clone();
        local.local_writes.clear();
        let selected = group
            .branches
            .as_slice()
            .iter()
            .find(|branch| self.guard(&branch.when, &local, traversal.map_indices))
            .map(|branch| &branch.node)
            .or(group.otherwise.as_deref())
            .ok_or(ReducerError::MissingChoiceRoute)?;
        self.trace_branch(&group.name, selected.name());
        let result = self.eval(selected, &mut local, traversal);
        merge_runtime_facts(&local, context)?;
        let status = result?;
        if let Status::Continue { position } = status {
            self.promote_group(
                (&group.name, &group.promoted_state_paths),
                (&local, context),
                traversal,
            )?;
            Ok(Status::Continue { position })
        } else {
            Ok(status)
        }
    }

    pub(super) fn eval_parallel(
        &mut self,
        group: &ParNode,
        context: &mut Context,
        traversal: Traversal<'_>,
    ) -> Result<Status, ReducerError> {
        let frontier = self.pending_frontier.clone();
        let checkpoint = self.trace_checkpoint();
        let probes = self.evaluate_parallel_branches(
            group,
            context,
            Traversal {
                mode: EvalMode::Probe,
                record_evidence: false,
                ..traversal
            },
        )?;
        let probe_trace = self.take_trace_since(checkpoint);
        let (mut ordered, required) = self.parallel_completions(group, &probes, traversal)?;
        ordered.sort_by_key(|(index, position)| (*position, *index));
        let join_position = ordered
            .get(required - 1)
            .map_or(HistoryPosition::MAX, |(_, position)| *position);
        let terminal = probes
            .iter()
            .enumerate()
            .filter(|(_, (status, _))| matches!(status, Status::Terminal { .. }))
            .min_by_key(|(index, (status, _))| (status.position(), *index));
        if let Some((index, (terminal, _))) = terminal
            && terminal.position() <= join_position
        {
            self.pending_frontier = frontier;
            return self.finish_parallel_terminal(
                GroupEvaluation {
                    group,
                    context,
                    traversal,
                },
                (index, terminal.clone()),
                probe_trace,
            );
        }
        if let Some(status) = self.unreached_parallel_join(
            GroupMutation {
                group,
                context: &mut *context,
                traversal,
            },
            ParallelProbeSummary {
                probes: &probes,
                completed: ordered.len(),
                required,
            },
        )? {
            if !matches!(status, Status::Pending) {
                if traversal.mode == EvalMode::Probe {
                    self.restore_trace(probe_trace)?;
                }
                self.pending_frontier = frontier;
            }
            return Ok(status);
        }
        self.pending_frontier = frontier;
        let winners = ordered.into_iter().take(required).collect::<Vec<_>>();
        let (joined, join_position, winner_set) = self.join_parallel_winners(
            GroupEvaluation {
                group,
                context: &*context,
                traversal,
            },
            &winners,
            (probes, probe_trace),
        )?;
        self.finish_parallel_join(
            GroupMutation {
                group,
                context,
                traversal,
            },
            ParallelJoinResult {
                branch_count: group.branches.as_slice().len(),
                required,
                joined,
                position: join_position,
                winners: winner_set,
            },
        )
    }

    fn finish_parallel_terminal(
        &mut self,
        evaluation: GroupEvaluation<'_, ParNode>,
        selected: (usize, Status),
        probe_trace: Vec<StructuralTrace>,
    ) -> Result<Status, ReducerError> {
        let GroupEvaluation {
            group,
            context,
            traversal,
        } = evaluation;
        let (index, terminal) = selected;
        if traversal.mode == EvalMode::Probe {
            let names = descendant_names(&group.branches.as_slice()[index]);
            self.restore_trace(
                probe_trace
                    .into_iter()
                    .filter(|record| names.contains(&record.node))
                    .collect(),
            )?;
            return Ok(terminal);
        }
        // Validate the actual terminal prefix once, retaining only the selected branch's
        // values and evidence. Sibling work uses the same closed replay as join losers.
        let position = terminal.position().max(traversal.after);
        let mut results = self.replay_parallel(
            GroupEvaluation {
                group,
                context,
                traversal: Traversal {
                    cutoff: position,
                    ..traversal
                },
            },
            Some(&[(index, position)]),
        )?;
        let (terminal, _) = results.swap_remove(index);
        if !matches!(terminal, Status::Terminal { .. }) {
            return Err(ReducerError::InconsistentHistory);
        }
        for (sibling, branch) in group.branches.as_slice().iter().enumerate() {
            if sibling != index {
                self.void_descendants(
                    branch,
                    VoidScope {
                        excluded_scope: None,
                        map_indices: traversal.map_indices,
                        cutoff: position,
                        reason: ExecutionVoidReason::ParallelJoin,
                        mode: traversal.mode,
                    },
                );
            }
        }
        Ok(terminal)
    }

    fn evaluate_parallel_branches(
        &mut self,
        group: &ParNode,
        context: &Context,
        traversal: Traversal<'_>,
    ) -> Result<Vec<(Status, Context)>, ReducerError> {
        let mut order = group
            .branches
            .as_slice()
            .iter()
            .enumerate()
            .collect::<Vec<_>>();
        order.sort_by_cached_key(|(index, branch)| {
            (self.last_service(branch, traversal.map_indices), *index)
        });
        let mut results = Vec::new();
        for (index, branch) in order {
            let mut branch_context = context.clone();
            branch_context.local_writes.clear();
            let status = self.probe(branch, &mut branch_context, traversal)?;
            results.push((index, (status, branch_context)));
        }
        results.sort_by_key(|(index, _)| *index);
        Ok(results.into_iter().map(|(_, result)| result).collect())
    }

    fn parallel_completions(
        &self,
        group: &ParNode,
        probes: &[(Status, Context)],
        traversal: Traversal<'_>,
    ) -> Result<(Vec<(usize, HistoryPosition)>, usize), ReducerError> {
        let mut completed = Vec::new();
        for (index, (status, branch_context)) in probes.iter().enumerate() {
            let Status::Continue { position } = status else {
                continue;
            };
            let satisfies = match &group.join {
                Join::First { when } => {
                    self.candidate_guard(when, branch_context, traversal.map_indices)
                        == openengine_cluster_protocol::GuardTruth::True
                }
                Join::All {} | Join::Any {} | Join::Quorum { .. } => true,
            };
            if satisfies {
                completed.push((index, *position));
            }
        }
        let required = parallel_join_required(&group.join, probes.len())?;
        Ok((completed, required))
    }

    fn unreached_parallel_join(
        &mut self,
        evaluation: GroupMutation<'_, ParNode>,
        summary: ParallelProbeSummary<'_>,
    ) -> Result<Option<Status>, ReducerError> {
        let GroupMutation {
            group,
            context,
            traversal,
        } = evaluation;
        if summary.completed >= summary.required {
            return Ok(None);
        }
        let potential = summary
            .probes
            .iter()
            .filter(|(status, _)| matches!(status, Status::Pending))
            .count();
        let settled = summary.completed + potential < summary.required;
        if !settled {
            self.continue_parallel_candidates(GroupMutation {
                group,
                context,
                traversal,
            })?;
            return Ok(Some(Status::Pending));
        }
        // Non-first branches either complete or propagate a terminal before this point.
        if !matches!(group.join, Join::First { .. }) {
            return Err(ReducerError::InconsistentHistory);
        }
        let mut rejected = summary
            .probes
            .iter()
            .filter_map(|(status, candidate)| {
                let qualifies = matches!(status, Status::Continue { .. })
                    && match &group.join {
                        Join::First { when } => {
                            self.candidate_guard(when, candidate, traversal.map_indices)
                                == openengine_cluster_protocol::GuardTruth::True
                        }
                        _ => true,
                    };
                (!qualifies && !matches!(status, Status::Pending)).then_some(status.position())
            })
            .collect::<Vec<_>>();
        rejected.sort_unstable();
        let position = rejected[summary.probes.len() - summary.required].max(traversal.after);
        if traversal.mode != EvalMode::Probe {
            self.replay_parallel(
                GroupEvaluation {
                    group,
                    context,
                    traversal: Traversal {
                        cutoff: position,
                        ..traversal
                    },
                },
                None,
            )?;
        }
        for branch in group.branches.as_slice() {
            self.void_descendants(
                branch,
                VoidScope {
                    excluded_scope: None,
                    map_indices: traversal.map_indices,
                    cutoff: position,
                    reason: ExecutionVoidReason::ParallelJoin,
                    mode: traversal.mode,
                },
            );
        }
        self.record_parallel_control(
            GroupMutation {
                group,
                context,
                traversal,
            },
            ParallelControlResult::NoSatisfier,
        );
        self.continue_decision(&group.name, traversal.mode);
        Ok(Some(Status::Continue { position }))
    }

    fn continue_parallel_candidates(
        &mut self,
        evaluation: GroupMutation<'_, ParNode>,
    ) -> Result<(), ReducerError> {
        let GroupMutation {
            group,
            context,
            traversal,
        } = evaluation;
        if traversal.mode != EvalMode::Probe {
            let mut branches = group
                .branches
                .as_slice()
                .iter()
                .enumerate()
                .collect::<Vec<_>>();
            branches.sort_by_cached_key(|(index, branch)| {
                (self.last_service(branch, traversal.map_indices), *index)
            });
            for (_, branch) in branches {
                let mut local = context.clone();
                let _ = self.eval(branch, &mut local, traversal)?;
            }
        }
        Ok(())
    }

    fn join_parallel_winners(
        &mut self,
        evaluation: GroupEvaluation<'_, ParNode>,
        winners: &[(usize, HistoryPosition)],
        discovered: (Vec<(Status, Context)>, Vec<StructuralTrace>),
    ) -> Result<(Context, HistoryPosition, BTreeSet<usize>), ReducerError> {
        let GroupEvaluation {
            group,
            context,
            traversal,
        } = evaluation;
        let join_position = winners
            .iter()
            .map(|(_, position)| *position)
            .max()
            .unwrap_or(HistoryPosition::ZERO);
        let winner_set = winners
            .iter()
            .map(|(index, _)| *index)
            .collect::<BTreeSet<_>>();
        let (probes, probe_trace) = discovered;
        let results = if traversal.mode == EvalMode::Probe {
            let names = winners
                .iter()
                .flat_map(|(index, _)| descendant_names(&group.branches.as_slice()[*index]))
                .collect::<BTreeSet<_>>();
            self.restore_trace(
                probe_trace
                    .into_iter()
                    .filter(|record| names.contains(&record.node))
                    .collect(),
            )?;
            probes
        } else {
            drop(probes);
            self.replay_parallel(
                GroupEvaluation {
                    group,
                    context,
                    traversal: Traversal {
                        cutoff: join_position,
                        ..traversal
                    },
                },
                Some(winners),
            )?
        };
        let mut joined = context.clone();
        joined.local_writes.clear();
        for (index, _) in winners {
            let (status, branch_context) = &results[*index];
            if !matches!(status, Status::Continue { .. }) {
                return Err(ReducerError::InconsistentHistory);
            }
            for path in
                promoted_write_paths(&branch_context.local_writes, &group.promoted_state_paths)
            {
                let value = select(&branch_context.state, &path)?.clone();
                set_path(&mut joined.state, &path, value)?;
                joined.local_writes.insert(path);
            }
            let branch_names = descendant_names(&group.branches.as_slice()[*index]);
            merge_scoped_runtime_facts(
                branch_context,
                &mut joined,
                &branch_names,
                traversal.map_indices,
            )?;
        }
        Ok((joined, join_position, winner_set))
    }

    // A closed window validates each branch once. Winners supply both the validated
    // context and public effects; discarded branches retain only execution ownership.
    fn replay_parallel(
        &mut self,
        evaluation: GroupEvaluation<'_, ParNode>,
        winners: Option<&[(usize, HistoryPosition)]>,
    ) -> Result<Vec<(Status, Context)>, ReducerError> {
        let GroupEvaluation {
            group,
            context,
            traversal,
        } = evaluation;
        let selected = |index| winners.is_some_and(|items| items.iter().any(|(i, _)| *i == index));
        let branches = group.branches.as_slice();
        let order = (0..branches.len())
            .filter(|index| !selected(*index))
            .chain(winners.into_iter().flatten().map(|(index, _)| *index));
        let mut results = Vec::with_capacity(branches.len());
        // Replay still follows winner history, but workspace effects follow authored order.
        let mut returns = BTreeMap::new();
        for index in order {
            let before = self.retained_handoffs.len();
            let mut local = context.clone();
            local.local_writes.clear();
            let retained = selected(index);
            // Discarded branches only own starts in this window. Replaying a history-free
            // branch could charge loop work that the selected decision never admitted.
            if !retained
                && winners.is_some()
                && !self.item_has_history(
                    &descendant_names(&branches[index]),
                    traversal.map_indices,
                    traversal,
                )
            {
                results.push((index, (Status::Pending, local)));
                continue;
            }
            let checkpoint = self.trace_checkpoint();
            let status = self.probe(
                &branches[index],
                &mut local,
                Traversal {
                    mode: if retained {
                        traversal.mode
                    } else {
                        EvalMode::Replay
                    },
                    record_evidence: traversal.record_evidence && (retained || winners.is_none()),
                    ..traversal
                },
            )?;
            if !matches!(status, Status::Pending) {
                self.confirm_work(&local, branches[index].name())?;
            }
            if !retained && winners.is_some() {
                drop(self.take_trace_since(checkpoint));
            }
            if self.retained_handoffs.len() > before {
                returns.insert(index, self.retained_handoffs.split_off(before));
            }
            results.push((index, (status, local)));
        }
        self.retained_handoffs
            .extend(returns.into_values().flatten());
        results.sort_by_key(|(index, _)| *index);
        Ok(results.into_iter().map(|(_, result)| result).collect())
    }

    fn finish_parallel_join(
        &mut self,
        evaluation: GroupMutation<'_, ParNode>,
        mut join: ParallelJoinResult,
    ) -> Result<Status, ReducerError> {
        let GroupMutation {
            group,
            context,
            traversal,
        } = evaluation;
        self.emit_parallel_promotion(group, &join.joined, traversal)?;
        join.joined
            .local_writes
            .extend(context.local_writes.clone());
        *context = join.joined;
        self.record_parallel_control(
            GroupMutation {
                group,
                context,
                traversal,
            },
            ParallelControlResult::Reached,
        );
        if join.required < join.branch_count {
            for (index, branch) in group.branches.as_slice().iter().enumerate() {
                if !join.winners.contains(&index) {
                    self.void_descendants(
                        branch,
                        VoidScope {
                            excluded_scope: None,
                            map_indices: traversal.map_indices,
                            cutoff: join.position,
                            reason: ExecutionVoidReason::ParallelJoin,
                            mode: traversal.mode,
                        },
                    );
                }
            }
        }
        self.continue_decision(&group.name, traversal.mode);
        Ok(Status::Continue {
            position: join.position,
        })
    }

    fn record_parallel_control(
        &mut self,
        evaluation: GroupMutation<'_, ParNode>,
        result: ParallelControlResult,
    ) {
        let GroupMutation {
            group,
            context,
            traversal,
        } = evaluation;
        let first = matches!(group.join, Join::First { .. });
        let label = match (first, result) {
            (true, ParallelControlResult::Reached) => "satisfied",
            (false, ParallelControlResult::Reached) => "reached",
            (_, ParallelControlResult::NoSatisfier) => "no_satisfier",
        };
        self.set_group_control(
            context,
            GroupControlUpdate {
                node: &group.name,
                field: if first { "raced" } else { "joined" },
                label,
                map_indices: traversal.map_indices,
            },
        );
    }

    fn emit_parallel_promotion(
        &mut self,
        group: &ParNode,
        joined: &Context,
        traversal: Traversal<'_>,
    ) -> Result<(), ReducerError> {
        if traversal.mode != EvalMode::Decide || group.promoted_state_paths.is_empty() {
            return Ok(());
        }
        let optional_paths = self
            .optional_promotions
            .get(&group.name)
            .ok_or(ReducerError::InconsistentHistory)?;
        let mut values = Vec::new();
        for path in &group.promoted_state_paths {
            if let Some(value) = promoted_value(
                &joined.state,
                path,
                &joined.local_writes,
                optional_paths.contains(path),
            )? {
                values.push(PromotedValue {
                    path: path.clone(),
                    value,
                });
            }
        }
        if values.is_empty() {
            return Ok(());
        }
        self.decisions.push(Decision::Promote {
            node: group.name.clone(),
            map_indices: traversal.map_indices.to_vec(),
            values,
        });
        Ok(())
    }
    // Control and voiding operations live in the control companion module.
}

fn parallel_join_required(join: &Join, branch_count: usize) -> Result<usize, ReducerError> {
    match join {
        Join::All {} => Ok(branch_count),
        Join::Any {} | Join::First { .. } => Ok(1),
        Join::Quorum { count } => {
            usize::try_from(count.get()).map_err(|_| ReducerError::IdentityOutOfRange)
        }
    }
}
