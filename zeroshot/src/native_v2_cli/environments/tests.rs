use std::ffi::OsString;
use std::path::Path;

use openengine_cluster_testkit::assertions::{AssertError, AssertValue};
use serde_json::json;

use super::*;
use crate::native_v2_cli::{NativeV2CliCommand, parse_native_v2_args};

const ENV: &str = "0192af4c-7b8c-744f-92d3-21cfaa1bc671";
const REV: &str = "0192af4c-7b8c-744f-92d3-21cfaa1bc672";
const FIRST: &str = "0192af4c-7b8c-744f-92d3-21cfaa1bc673";
const SECOND: &str = "0192af4c-7b8c-744f-92d3-21cfaa1bc674";

fn cli(args: &[&str]) -> Result<NativeV2CliCommand, Error> {
    let argv = std::iter::once("environment").chain(args.iter().copied());
    parse_native_v2_args(argv.map(OsString::from))
}

#[test]
fn selectors_reuse_run_syntax_and_removal_needs_a_revision() {
    use NativeV2CliCommand::Environment;
    use EnvironmentCommand as Cmd;
    assert!(
        matches!(cli(&["list"]).assert_value(), Environment(Cmd::List { options, scope: Scope::User })
        if options.target == "platform" && !options.json)
    );
    assert!(
        matches!(cli(&["list", "--scope", "org", "--target", "lab", "--json"]).assert_value(),
        Environment(Cmd::List { options, scope: Scope::Org }) if options.target == "lab" && options.json)
    );
    assert!(
        matches!(cli(&["set", "-"]).assert_value(), Environment(Cmd::Set { file, .. }) if file == Path::new("-"))
    );
    let selector = format!("org:{ENV}");
    assert!(
        matches!(cli(&["show", &selector]).assert_value(), Environment(Cmd::Show { environment, .. })
        if environment.scope == Scope::Org && environment.id == ENV)
    );
    assert!(
        matches!(cli(&["remove", &selector, "--revision", REV]).assert_value(),
        Environment(Cmd::Remove { revision, .. }) if revision.to_string() == REV)
    );
    assert!(cli(&["list", "--scope", "local"]).is_err());
    assert!(cli(&["show", ENV]).is_err());
    assert!(cli(&["remove", &selector]).is_err());
    assert!(cli(&["remove", &selector, "--revision", "latest"]).is_err());
}

fn resource() -> Value {
    json!({
        "id":ENV, "revision":REV, "name":"test",
        "definition":{"startup":"./start.sh","variables":{"MODE":"build"}},
        "seeds":[{"address":{"scope":{"kind":"user"},"path":"app"},"member":""}],
        "repositoryFormat":"typed",
        "repositories":[{"id":5,"name":"team/repo"}, {"repository":{
            "provider":"source.gitlab","baseUrl":"https://git.example.com","id":"92","name":"b/project"
        }}],
        "githubAccess":{"mode":"disabled","repositories":[],"permissions":{}},
        "egress":{"mode":"all","additionalHosts":[]},"privateAccess":[]
    })
}

fn submission(doc: &Value) -> Result<(Scope, Value), Error> {
    document::parse(&serde_json::to_vec(doc).assert_value())
}

#[test]
fn environment_names_follow_the_workspace_rules() {
    let create = |name: &str| submission(&json!({"scope":"user", "name":name, "definition":{}}));
    for invalid in ["", "two words", "-starts", "a/b", &"a".repeat(65)] {
        assert!(create(invalid).is_err());
    }
    assert!(create("7.build_A-b").is_ok());
    assert!(create(&"a".repeat(64)).is_ok());
}

#[test]
fn creation_uses_explicit_scope_and_a_create_only_guard() {
    let mut doc = json!({"scope":"user", "name":"test", "definition":{}, "targetId":FIRST});
    let (scope, body) = submission(&doc).assert_value();
    assert_eq!(scope, Scope::User);
    assert_eq!(body["targetId"], FIRST);
    assert_eq!(body.get("expectedRevision"), Some(&Value::Null));
    assert!(body.get("id").is_none() && body.get("scope").is_none());
    doc["id"] = json!(ENV);
    assert!(submission(&doc).is_err());
    doc.as_object_mut().assert_value().remove("id");
    doc["revision"] = json!(REV);
    assert!(submission(&doc).is_err());
    assert!(submission(&json!({"name":"x","definition":{}})).is_err());
}

#[test]
fn show_to_set_preserves_placement_and_assignments_without_echoing_private_user_routes() {
    let mut source = resource();
    source["targetId"] = json!(FIRST);
    source["targetPool"] =
        json!({"fallbackTargetIds":[SECOND],"hostedFallback":{"size":"medium"},"platformCli":true});
    let doc = document::export(Scope::User, source.clone(), Some(ENV)).assert_value();
    assert_eq!(doc["scope"], "user");
    assert!(doc.get("repositoryFormat").is_none() && doc.get("privateAccess").is_none());
    let mut edited = doc.clone();
    edited["id"] = json!(ENV.to_ascii_uppercase().replace('-', ""));
    let (_, body) = submission(&edited).assert_value();
    assert_eq!(body["id"], ENV);
    assert_eq!(body["expectedRevision"], REV);
    for key in [
        "targetId",
        "targetPool",
        "repositoryFormat",
        "repositories",
        "githubAccess",
        "egress",
        "seeds",
    ] {
        assert_eq!(body[key], source[key]);
    }
    assert!(body.get("privateAccess").is_none());
    let mut summary = Vec::new();
    print_summary(&mut summary, &doc).assert_value();
    let summary = String::from_utf8(summary).assert_value();
    assert!(summary.contains(&format!("user:{ENV}")));
    assert!(summary.contains(&format!("{FIRST}, {SECOND}")));
    assert!(summary.contains("medium"));
    assert!(!summary.contains("./start.sh"));
}

#[test]
fn replacing_an_org_environment_supports_explicit_clears() {
    let mut source = resource();
    source["definition"]["size"] = json!("large");
    source["privateAccess"] = json!([{"origin":"https://internal.example.com","networkId":FIRST}]);
    let mut doc = document::export(Scope::Org, source.clone(), Some(ENV)).assert_value();
    assert_eq!(doc["privateAccess"], source["privateAccess"]);
    doc["privateAccess"] = json!([]);
    doc["repositories"] = json!([]);
    doc["definition"] = json!({});
    let (_, body) = submission(&doc).assert_value();
    assert_eq!(body["privateAccess"], json!([]));
    assert_eq!(body["repositories"], json!([]));
    assert_eq!(body["repositoryFormat"], "typed");
    assert_eq!(body["definition"], json!({"size":null}));
    for key in ["targetId", "targetPool"] {
        assert_eq!(body.get(key), Some(&Value::Null));
    }
    for key in [
        "privateAccess",
        "targetId",
        "targetPool",
        "githubAccess",
        "seeds",
        "egress",
        "repositories",
        "definition",
    ] {
        let mut partial = doc.clone();
        partial.as_object_mut().assert_value().remove(key);
        assert!(submission(&partial).is_err(), "missing {key}");
    }
}

#[test]
fn typed_list_retains_placement_and_repository_details_without_becoming_a_replacement() {
    let summary = json!({
        "name":"builder", "id":ENV, "revision":REV, "repositories":resource()["repositories"],
        "targetId":FIRST, "targetPool":{
            "fallbackTargetIds":[SECOND], "requirements":{"minMemoryMiB":4096},
            "runnerSeeds":["build/tools"]
        }
    });
    let other = json!({
        "name":"hosted", "id":SECOND, "revision":REV, "hasSeeds":true, "repositories":[],
        "targetId":FIRST, "targetPool":{"hostedFallback":{"size":"medium"}}
    });
    let response = json!({"repositoryFormat":"typed", "environments":[summary, other]});
    let rows = document::list(Scope::Org, response).assert_value();
    assert_eq!(rows.len(), 2);
    for (row, mut expected) in rows.iter().zip([summary, other]) {
        expected["scope"] = json!("org");
        assert_eq!(row, &expected);
        assert!(submission(row).is_err());
    }
}

#[test]
fn rejects_incomplete_reads_and_ambiguous_inputs() {
    let mut source = resource();
    assert!(document::export(Scope::User, source.clone(), Some(FIRST)).is_err());
    source
        .as_object_mut()
        .assert_value()
        .remove("repositoryFormat");
    assert!(document::export(Scope::User, source, Some(ENV)).is_err());
    assert!(document::list(Scope::Org, json!({"environments":[]})).is_err());
    let mut doc = document::export(Scope::User, resource(), None).assert_value();
    doc["targetPool"] = json!({"fallbackTargetIds":[SECOND]});
    assert!(submission(&doc).is_err());
    doc["targetPool"] = Value::Null;
    doc["privateAccess"] = json!([{"origin":"https://internal.example.com","networkId":FIRST}]);
    assert!(submission(&doc).is_err());
    doc["privateAccess"] = json!([]);
    doc["unexpected"] = json!("sensitive_input");
    let problem = submission(&doc).assert_error();
    assert!(!problem.to_string().contains("sensitive_input"));
}
