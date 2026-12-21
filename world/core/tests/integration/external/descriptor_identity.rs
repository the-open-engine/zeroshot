use super::*;

fn descriptor(id: &str, format: &str, pattern: &str) -> String {
    format!(
        r##"id = "{id}"
name = "Fixture agent"
process_names = ["{id}"]
format = "{format}"
[transcript]
root = "~/.sessions"
pattern = "{pattern}"
key = "session"
metadata_root = "~/.status"
open_pattern = 'presence/([^/]+)\.lock$'
[style]
color = "#ff00aa"
cloak = "#440033"
glow = "pink"
"##
    )
}

fn records(format: &str, repo: &Path, sid: &str) -> Vec<Value> {
    let at = iso_ms(Some((NOW - 100) * 1000));
    match format {
        "antigravity" => vec![
            json!({"type":"USER_INPUT","created_at":at,"content":sid}),
            json!({"created_at":at,"tool_calls":[{"arguments":{"Path":repo.join("src/main.rs")}}]}),
        ],
        "claude" => {
            vec![json!({"type":"user","cwd":repo,"timestamp":at,"message":{"content":sid}})]
        }
        "pi" => vec![json!({"type":"session","id":sid,"cwd":repo,"timestamp":at})],
        _ => vec![
            json!({"type":"session.start","timestamp":at,"data":{"context":{"cwd":repo},"content":sid}}),
        ],
    }
}

fn history(home: &Path, repo: &Path, live: &[Value]) -> Vec<Value> {
    history_with(
        &[json!({"factory":"repo","kind":"repo","repoRoot":repo})],
        &[],
        live,
        HistoryOptions {
            home,
            config_dir: &home.join(".config/zeroshot-world"),
            cache_dir: &home.join("cache"),
            now: NOW as f64,
            record_observations: false,
            match_folder: &folder,
        },
    )
}

#[test]
fn descriptor_session_identity_survives_flat_nested_and_original_layouts() {
    let workspace = tempdir().unwrap();
    let repo = repo(workspace.path(), "repo", None);
    for format in ["copilot", "antigravity", "claude", "pi"] {
        // Flat, session directory with nested file, and prefixed recursive layouts.
        for pattern in [
            "{session}.jsonl",
            "{session}/.system_generated/logs/transcript.jsonl",
            "archive/**/run-{session}.events",
        ] {
            let home = tempdir().unwrap();
            let config = home.path().join(".config/zeroshot-world/harnesses");
            fs::create_dir_all(&config).unwrap();
            fs::write(
                config.join("fixture.toml"),
                descriptor("fixture-agent", format, pattern),
            )
            .unwrap();
            // Also guard against shortening two distinct IDs to their shared first 16 characters.
            let sessions = [
                "same-sixteen-character-prefix-one",
                "same-sixteen-character-prefix-two",
            ];
            for sid in sessions {
                let path = home.path().join(".sessions").join(
                    pattern
                        .replace("{session}", sid)
                        .replace("**", "year/month"),
                );
                write(&path, &records(format, &repo, sid), NOW - 30);
            }
            let expected: BTreeSet<_> = sessions.map(|sid| format!("fixture-agent:{sid}")).into();
            for _ in 0..2 {
                // The second read uses persisted parsed contents.
                let rows = history(home.path(), &repo, &[]);
                let actual: BTreeSet<_> = rows
                    .iter()
                    .map(|r| r["id"].as_str().unwrap().to_owned())
                    .collect();
                assert_eq!(actual, expected, "{format} {pattern}");
            }
        }
    }
}

#[test]
fn shared_parse_cache_does_not_own_descriptor_session_identity() {
    let workspace = tempdir().unwrap();
    let repo = repo(workspace.path(), "repo", None);
    for (format, expected) in [
        ("copilot", ["prefix-agent:one", "whole-agent:run-one"]),
        (
            "pi",
            ["prefix-agent:embedded-id", "whole-agent:embedded-id"],
        ),
    ] {
        let home = tempdir().unwrap();
        let config = home.path().join(".config/zeroshot-world/harnesses");
        fs::create_dir_all(&config).unwrap();
        for (id, pattern) in [
            ("prefix-agent", "run-{session}.jsonl"),
            ("whole-agent", "{session}.jsonl"),
        ] {
            fs::write(
                config.join(format!("{id}.toml")),
                descriptor(id, format, pattern),
            )
            .unwrap();
        }
        write(
            &home.path().join(".sessions/run-one.jsonl"),
            &records(format, &repo, "embedded-id"),
            NOW - 30,
        );
        for _ in 0..2 {
            let rows = history(home.path(), &repo, &[]);
            let ids: BTreeSet<_> = rows.iter().map(|r| r["id"].as_str().unwrap()).collect();
            assert_eq!(ids, BTreeSet::from(expected));
        }
    }
}
