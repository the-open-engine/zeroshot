//! Only the authenticated reverse listener exposes this command. Its control-plane
//! caller owns the public run, selects the operation UUID and supplies fresh secrets.
use super::*;

impl Coordinator {
    pub(crate) async fn registered(
        self: &Arc<Self>,
        request: RegisteredRecovery,
    ) -> Result<RegisteredRecoveryReply, Error> {
        use RegisteredRecoveryReply as Reply;
        match request {
            RegisteredRecovery::Timeline { run_id } => {
                use crate::native_v2_observability::lineage::UnrecordedCut;
                let family = self
                    .controller
                    .run_lineage(&run_id)
                    .await
                    .map_err(|_| unavailable())?;
                if family.root() != &run_id {
                    return Ok(Reply::Refused);
                }
                let timeline = self
                    .controller
                    .observations()
                    .history_timeline(&family, UnrecordedCut::Refuse)
                    .await
                    .map_err(|_| unavailable())?;
                Ok(Reply::Timeline {
                    timeline: serde_json::to_value(timeline).map_err(|_| unavailable())?,
                })
            }
            RegisteredRecovery::Inspect { run_id } => {
                let records = self.records.lock().await;
                let Some(r) = records.get(&run_id) else {
                    return Ok(Reply::Refused);
                };
                let Some(current) = r.current().cloned() else {
                    return Ok(Reply::Busy);
                };
                Ok(Reply::State(RegisteredRecoveryState {
                    run_id,
                    current,
                    retained_until_ms: r.deadline,
                    recoverable: r.can_resume(),
                    pending: r
                        .work
                        .as_ref()
                        .filter(|w| Some(&w.id) != r.current())
                        .map(|w| w.id.clone()),
                }))
            }
            RegisteredRecovery::Resume {
                previous,
                successor,
                params,
                upstream_proxy,
            } => {
                if params.runtime.is_some()
                    || params.answer_vector_id.is_some()
                    || matches!(
                        params.from,
                        Some(RunResumeFrom::Answer { .. } | RunResumeFrom::Expiry { .. })
                    )
                {
                    return Ok(Reply::Refused);
                }
                if upstream_proxy.is_some()
                    && !self.policy.as_ref().is_some_and(|p| {
                        p.offers(crate::native_v2_cli::OptionalCapability::UpstreamProxy)
                    })
                {
                    return Ok(Reply::Refused);
                }
                self.resume(*params, Some((previous, successor.clone())), upstream_proxy)
                    .await?;
                Ok(Reply::Accepted { successor })
            }
            RegisteredRecovery::Discard { run_id, previous } => {
                let receipt = self.discard(run_id, Some(previous)).await?;
                Ok(Reply::Discarded {
                    discarded: receipt.discarded,
                })
            }
        }
    }
}
