use std::{env, fs, process::Command};

fn git(args: &[&str]) -> Option<String> {
    let out = Command::new("git").args(args).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8(out.stdout).ok()?;
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn main() {
    println!("cargo:rerun-if-env-changed=ZEROSHOT_WORLD_GIT_SHA");
    if let Some(head) = git(&["rev-parse", "--git-path", "HEAD"]) {
        println!("cargo:rerun-if-changed={head}");
        if let Ok(raw) = fs::read_to_string(&head)
            && let Some(sym) = raw.trim().strip_prefix("ref: ")
            && let Some(ref_path) = git(&["rev-parse", "--git-path", sym])
        {
            println!("cargo:rerun-if-changed={ref_path}");
        }
    }
    let pkg = env!("CARGO_PKG_VERSION");
    let sha = env::var("ZEROSHOT_WORLD_GIT_SHA")
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(|| git(&["rev-parse", "--short", "HEAD"]));
    let version = match sha {
        Some(sha) => format!("{pkg} ({sha})"),
        None => pkg.to_owned(),
    };
    println!("cargo:rustc-env=ZEROSHOT_WORLD_VERSION={version}");
}
