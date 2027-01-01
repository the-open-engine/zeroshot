//! Keep OS process execution behind the host interface.
use regex::Regex;
use std::{
    fs,
    path::{Path, PathBuf},
};

fn rust_files(dir: &Path, paths: &mut Vec<PathBuf>) {
    for item in fs::read_dir(dir).unwrap() {
        let path = item.unwrap().path();
        if path.is_dir() {
            rust_files(&path, paths);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            paths.push(path);
        }
    }
}

#[test]
fn only_host_executes_subprocesses_or_signals_process_groups() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let host = src.join("host.rs");
    let host_dir = src.join("host");
    let forbidden = Regex::new(
        r"(?s)\b(?:process\s*::\s*(?:\{[^{};]*?)?\bCommand|libc\s*::\s*(?:\{[^{};]*?)?\bkillpg)\b",
    )
    .unwrap();
    let mut files = Vec::new();
    rust_files(&src, &mut files);
    assert!(files.contains(&host));
    let offenders: Vec<_> = files
        .iter()
        .filter(|file| **file != host && !file.starts_with(&host_dir))
        .filter(|file| forbidden.is_match(&fs::read_to_string(file).unwrap()))
        .collect();
    assert!(
        offenders.is_empty(),
        "OS process access must go through the host module: {offenders:?}"
    );
}

fn source_files(dir: &Path, paths: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            source_files(&path, paths);
        } else if path
            .extension()
            .is_some_and(|ext| ["rs", "ts", "tsx", "js"].iter().any(|s| ext == *s))
        {
            paths.push(path);
        }
    }
}

#[test]
fn tool_names_live_only_in_descriptors_format_parsers_or_tests() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let core = root.join("core/src");
    let registry =
        zeroshot_world_core::agents::harnesses::Registry::load(&root.join("does-not-exist"));
    let names = registry
        .tools
        .iter()
        .flat_map(|d| [&d.id, &d.label].into_iter())
        .map(|name| regex::escape(name))
        .collect::<Vec<_>>()
        .join("|");
    // Word boundaries avoid mathematical PI and identifiers unrelated to tool identity.
    let forbidden = Regex::new(&format!(r#"(?i)\b(?:{names})\b"#)).unwrap();
    let parsers = [
        "agents/transcript.rs",
        "agents/transcript/",
        "agents/thread_store.rs",
        "agents/thread_store/",
        "agents/sessions.rs",
        "agents/harnesses/format.rs",
    ];
    let mut files = Vec::new();
    source_files(&core, &mut files);
    source_files(&root.join("cli/src"), &mut files);
    source_files(&root.join("web/src"), &mut files);
    let mut offenders = Vec::new();
    for file in files {
        let relative = file
            .strip_prefix(&core)
            .unwrap_or(&file)
            .to_string_lossy()
            .replace('\\', "/");
        if parsers
            .iter()
            .any(|p| relative == *p || p.ends_with('/') && relative.starts_with(p))
            || file
                .file_stem()
                .unwrap()
                .to_string_lossy()
                .ends_with("tests")
        {
            continue;
        }
        let text = fs::read_to_string(&file).unwrap();
        let production = text.split("#[cfg(test)]").next().unwrap();
        for (line, text) in production.lines().enumerate() {
            // PI is the standard math constant, not a tool name.
            let text = text
                .replace("Math.PI", "Math.CONSTANT")
                .replace("std::f64::consts::PI", "CONSTANT");
            if forbidden.is_match(&text) {
                offenders.push(format!("{}:{}: {text}", file.display(), line + 1));
            }
        }
    }
    assert!(
        offenders.is_empty(),
        "Tool policy belongs in a descriptor, not these sources:\n{}",
        offenders.join("\n")
    );
}
