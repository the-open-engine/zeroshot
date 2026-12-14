use std::{fs, path::Path};

fn watch_tree(dir: &Path) {
    println!("cargo:rerun-if-changed={}", dir.display());
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                watch_tree(&path);
            } else {
                println!("cargo:rerun-if-changed={}", path.display());
            }
        }
    }
}

/// The linked opcore's locked version and exact source revision, so import graph disk entries
/// written by one opcore are never served by another. The crate version alone spans many commits.
fn locked_opcore() -> String {
    let lock = Path::new(env!("CARGO_MANIFEST_DIR")).join("../Cargo.lock");
    println!("cargo:rerun-if-changed={}", lock.display());
    let text = fs::read_to_string(&lock).unwrap_or_default();
    let package = text
        .split("[[package]]")
        .find(|package| package.lines().any(|line| line == "name = \"opcore\""));
    let field = |name: &str| {
        package?
            .lines()
            .find_map(|line| line.strip_prefix(name)?.strip_prefix(" = \""))
            .map(|value| value.trim_end_matches('"').to_owned())
    };
    match (field("version"), field("source")) {
        (Some(version), Some(source)) => format!("opcore {version} {source}"),
        _ => panic!("Cargo.lock does not lock opcore; run cargo build from the workspace"),
    }
}

fn main() {
    if std::env::var_os("CARGO_CFG_UNIX").is_some() {
        println!("cargo:rustc-env=ZW_LINKED_OPCORE={}", locked_opcore());
    }
    watch_tree(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src/agents/harnesses/builtin"));
    let dist = Path::new(env!("CARGO_MANIFEST_DIR")).join("../web/dist");
    watch_tree(&dist);
    for entry in [
        "index.html",
        "embed.html",
        "ui/iso-kit.js",
        "ui/skin-contract.js",
    ] {
        let target = dist.join(entry);
        if !target.is_file() {
            panic!(
                "missing built web asset {}; run `npm --prefix web run build` before cargo build",
                target.display()
            );
        }
    }
}
