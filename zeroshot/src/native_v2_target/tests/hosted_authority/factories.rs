use std::collections::BTreeSet;

use openengine_cluster_testkit::assertions::AssertValue;

use super::super::fixtures::{hosted_target, temp_root};
use super::*;

#[tokio::test]
async fn world_factory_snapshot_records_successful_empty_scope_listings() {
    for (org_succeeds, user_succeeds) in
        [(true, true), (true, false), (false, true), (false, false)]
    {
        let root = temp_root();
        let (listener, address, origin) = bind_target_authority().await;
        let server_origin = origin.clone();
        let server = tokio::spawn(async move {
            let mut token_index = 0;
            let mut listings = 0;
            while listings < 2 {
                let (mut stream, _) = listener.accept().await.assert_value();
                let request = read_http_request(&mut stream).await;
                let succeeds = match request.path.as_str() {
                    "/native-v2/workspaces/org/factories" => Some(org_succeeds),
                    "/native-v2/workspaces/user/factories" => Some(user_succeeds),
                    _ => None,
                };
                if let Some(succeeds) = succeeds {
                    listings += 1;
                    assert_eq!(request.method, "GET");
                    assert_eq!(request.authorization.as_deref(), Some("Bearer access-1"));
                    write_http_response_with_status(
                        &mut stream,
                        if succeeds {
                            "200 OK"
                        } else {
                            "503 Service Unavailable"
                        },
                        if succeeds {
                            r#"{"factories":[]}"#
                        } else {
                            "{}"
                        },
                    )
                    .await;
                } else {
                    let body =
                        authority_response(&request, &server_origin, address, &mut token_index);
                    write_http_response(&mut stream, &body).await;
                }
            }
        });
        let (credentials, authority) = test_authority(&root);
        let target = hosted_target("world", origin);
        credentials
            .set(&target.id, "refresh-0")
            .await
            .assert_value();
        let result = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            authority.hosted_factories_snapshot(&target),
        )
        .await
        .assert_value();
        server.await.assert_value();

        let expected: BTreeSet<_> = [("org", org_succeeds), ("user", user_succeeds)]
            .into_iter()
            .filter(|(_, succeeds)| *succeeds)
            .map(|(scope, _)| scope.to_owned())
            .collect();
        if expected.is_empty() {
            assert!(result.is_err());
        } else {
            let snapshot = result.assert_value();
            assert_eq!(snapshot.succeeded_scopes, expected);
            assert!(snapshot.factories.is_empty());
        }
    }
}
