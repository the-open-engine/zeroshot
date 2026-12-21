use super::*;
use crate::issue_tracker::write::{JIRA, LINEAR, TrackerApi};
use crate::source_code_provider::{SourceCommentAuthority, SourceDeliveryCredential};

/// Fail only after each remote POST returns, then resume through the normal issue publication path.
#[tokio::test]
#[ignore = "creates and closes a disposable issue on each explicitly configured tracker"]
async fn live_tracker_recovery_after_lost_confirmation() {
    let environment: BTreeMap<_, _> = std::env::vars().collect();
    let network = ForgeNetwork::from_snapshot(&environment);
    for (provider, prefix, project_var, route, token_field) in [
        (
            JIRA,
            "TEST_JIRA_SITE",
            "TEST_JIRA_PROJECT",
            "projects",
            "JIRA_API_TOKEN",
        ),
        (
            LINEAR,
            "TEST_LINEAR_SITE",
            "TEST_LINEAR_TEAM",
            "team",
            "LINEAR_API_KEY",
        ),
    ] {
        let site = &environment[prefix];
        let project = &environment[project_var];
        let container = format!("{site}/{route}/{project}");
        let token = &environment[token_field];
        let mut values = BTreeMap::from([
            ("RESOURCE_PROVIDER", provider),
            ("RESOURCE_BASE_URL", site.as_str()),
            (token_field, token.as_str()),
        ]);
        for name in [
            "JIRA_EMAIL",
            "JIRA_CLOUD_ID",
            "JIRA_ISSUE_TYPE",
            "JIRA_CREATE_FIELDS",
            "JIRA_DONE_TRANSITION",
            "JIRA_TRANSITION_FIELDS",
            "LINEAR_DONE_STATE",
        ] {
            if name.starts_with(if provider == JIRA { "JIRA_" } else { "LINEAR_" })
                && let Some(v) = environment.get(name)
            {
                values.insert(name, v);
            }
        }
        let binding:NodeRuntimeBinding=serde_json::from_value(json!({"kind":"issue_delivery","connections":{"test":values.keys().collect::<Vec<_>>()},"destinations":[container]})).unwrap();
        let env = ResolvedEnvironment::exact(
            &binding,
            values
                .into_iter()
                .map(|(name, value)| {
                    (
                        EnvironmentVariableName::new(name).unwrap(),
                        value.to_owned(),
                    )
                })
                .collect(),
        )
        .unwrap();
        let forge = SourceForgeIdentity {
            provider: SourceForgeProviderId::new(provider).unwrap(),
            repository: SourceRepositoryId::new(project.as_str()).unwrap(),
            base_url: Some(SourceForgeBaseUrl::new(site).unwrap()),
        };
        let store = Arc::new(Store::default());
        let api = TrackerApi::new(provider, site, &env, network.clone()).unwrap();
        let adapter = IssueDeliveryAdapter {
            lineage: openengine_cluster_protocol::RunId::new("tracker-e2e"),
            api: IssueApi::with_tracker(&forge, network.clone(), api).unwrap(),
            forge,
            store: store.clone(),
            serial: Default::default(),
        };
        let publish = async |input: Value| {
            let mut call = invocation(&adapter, input).await;
            call.node.binding = binding.clone();
            call.environment = env.clone();
            let (_cancel, control, _durable) =
                crate::native_v2_runner::test_support::control_with_capacity(32);
            adapter.run(call, control).await
        };
        let input = json!({"issues":[{"url":container,"title":format!("Zeroshot synthetic lost confirmation {}",uuid::Uuid::now_v7()),"body":"Disposable recovery fixture."}]});
        store.fail.store(true, Ordering::SeqCst);
        assert!(
            publish(input.clone())
                .await
                .unwrap_err()
                .to_string()
                .contains("interrupted before confirmation")
        );
        let mut url = None;
        for _ in 0..15 {
            match publish(input.clone()).await {
                Ok(WorkerOutcome::Verifier { output, .. }) => {
                    url = Some(output["issues"][0]["url"].as_str().unwrap().to_owned());
                    break;
                }
                Err(e) if e.to_string().contains("delivery_unconfirmed") => {
                    tokio::time::sleep(Duration::from_secs(2)).await
                }
                other => panic!("unexpected recovery outcome: {other:?}"),
            }
        }
        let url = url.expect("recover exact native issue");
        let text = "Synthetic ordered note after an ambiguous create.";
        let comment = json!({"issues":[{"url":url,"comments":[text]}]});
        store.fail.store(true, Ordering::SeqCst);
        assert!(
            publish(comment.clone())
                .await
                .unwrap_err()
                .to_string()
                .contains("interrupted before confirmation")
        );
        publish(comment.clone()).await.unwrap();
        publish(comment).await.unwrap();
        let api = adapter.api.tracker.as_ref().unwrap();
        let dest = api.resolve_destination(&url).unwrap().unwrap();
        let cred = SourceDeliveryCredential::token(token);
        let notes = api.list_comments(&dest, 1, cred).await.unwrap();
        assert!(!notes.has_more);
        assert_eq!(notes.comments.len(), 1);
        assert_eq!(notes.comments[0].body, text);
        assert_eq!(notes.comments[0].author, api.actor(cred).await.unwrap());
        publish(json!({"issues":[{"url":url,"close":true}]}))
            .await
            .unwrap();
        eprintln!(
            "{provider} recovered issue and comment after two lost confirmations, then closed {url}; {}",
            notes.comments[0].url
        );
    }
}
