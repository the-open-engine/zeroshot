use std::fs;
use tempfile::tempdir;
use zeroshot_world_core::agents::harnesses::{Format, Registry};

#[test]
fn field_overrides_preserve_siblings_and_invalid_files_do_not_erase_tools() {
    let dir = tempdir().unwrap();
    fs::write(
        dir.path().join("10-style.toml"),
        "id = 'opencode'\n[style]\ncolor = '#112233'\n",
    )
    .unwrap();
    fs::write(
        dir.path().join("20-invalid.toml"),
        "id = 'opencode'\nformat = 'unknown-parser'\n",
    )
    .unwrap();
    fs::write(
        dir.path().join("30-remote.toml"),
        "id = 'pi'\n[transcript]\nroot = 'https://example.org/transcripts'\n",
    )
    .unwrap();
    fs::write(
        dir.path().join("40-legacy.toml"),
        "id = 'claude'\nlabel = 'archive'\n[acp]\ncommand = 'ignored'\n[working]\nrecent_seconds = 5\n",
    )
    .unwrap();
    let registry = Registry::load(dir.path());
    assert_eq!(registry.errors.len(), 3);
    let tool = registry.get("opencode").unwrap();
    assert_eq!(tool.style.color, "#112233");
    assert_eq!(tool.style.cloak, "#1c6075");
    assert_eq!(tool.format, Format::Parts);
    assert!(!registry.get("pi").unwrap().transcript.root.contains("://"));
    assert_eq!(registry.get("claude").unwrap().label, "claude");
    assert!(
        registry
            .errors
            .iter()
            .any(|e| e.contains("40-legacy.toml") && e.contains("unknown field"))
    );
    let catalog = registry.public();
    assert!(
        catalog
            .iter()
            .all(|d| d.get("acp").is_none() && d.get("transcript").is_none())
    );
}

#[cfg(unix)]
#[test]
fn recursive_locations_skip_directory_symlinks_and_do_not_duplicate_matches() {
    let home = tempdir().unwrap();
    let config = home.path().join("config");
    fs::create_dir_all(&config).unwrap();
    fs::write(
        config.join("demo.toml"),
        include_str!("../../../web/tests/fixtures/harnesses/demo.toml")
            .replace("pattern = \"*.jsonl\"", "pattern = \"**/**/*.jsonl\""),
    )
    .unwrap();
    let root = home.path().join(".demo/sessions");
    fs::create_dir_all(root.join("nested")).unwrap();
    let transcript = root.join("nested/session.jsonl");
    fs::write(&transcript, "{}\n").unwrap();
    std::os::unix::fs::symlink(&root, root.join("nested/loop")).unwrap();
    let registry = Registry::load(&config);
    assert_eq!(
        registry
            .get("demo-agent")
            .unwrap()
            .transcript
            .paths(home.path()),
        [transcript]
    );
}

#[path = "harness_descriptor_tests/architecture.rs"]
mod architecture;
