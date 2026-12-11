use std::process::Command;

fn main() {
    println!("cargo:rerun-if-env-changed=GITHUB_SHA");
    println!("cargo:rerun-if-env-changed=YUMYUM_GIT_SHA");
    watch_git_head();

    let sha = std::env::var("YUMYUM_GIT_SHA")
        .ok()
        .and_then(|value| normalize_sha(&value))
        .or_else(|| {
            std::env::var("GITHUB_SHA")
                .ok()
                .and_then(|value| normalize_sha(&value))
        })
        .or_else(git_head)
        .unwrap_or_default();
    let dirty = if sha.is_empty() || !git_dirty() {
        "0"
    } else {
        "1"
    };

    println!("cargo:rustc-env=YUMYUM_GIT_SHA={sha}");
    println!("cargo:rustc-env=YUMYUM_GIT_DIRTY={dirty}");
}

fn watch_git_head() {
    let Some(head) = git_path("HEAD") else {
        return;
    };
    println!("cargo:rerun-if-changed={head}");
    let Ok(contents) = std::fs::read_to_string(&head) else {
        return;
    };
    if let Some(spec) = contents.trim().strip_prefix("ref: ")
        && let Some(ref_path) = git_path(spec)
    {
        println!("cargo:rerun-if-changed={ref_path}");
    }
}

fn git_head() -> Option<String> {
    let output = git(["rev-parse", "HEAD"])?;
    normalize_sha(&String::from_utf8(output).ok()?)
}

/// Tracked edits only. Untracked files are not part of the binary.
fn git_dirty() -> bool {
    let unstaged = git_status(["diff", "--quiet"]);
    let staged = git_status(["diff", "--cached", "--quiet"]);
    match (unstaged, staged) {
        (Some(unstaged), Some(staged)) => !unstaged || !staged,
        _ => false,
    }
}

fn git_status<const N: usize>(args: [&str; N]) -> Option<bool> {
    let status = Command::new("git")
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .status()
        .ok()?;
    Some(status.success())
}

fn git(args: impl IntoIterator<Item = &'static str>) -> Option<Vec<u8>> {
    let output = Command::new("git")
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .ok()?;
    output.status.success().then_some(output.stdout)
}

fn git_path(spec: &str) -> Option<String> {
    let output = Command::new("git")
        .args(["rev-parse", "--path-format=absolute", "--git-path", spec])
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let path = String::from_utf8(output.stdout).ok()?;
    let path = path.trim();
    (!path.is_empty()).then(|| path.to_string())
}

fn normalize_sha(value: &str) -> Option<String> {
    let value = value.trim().to_ascii_lowercase();
    if value.len() == 40 && value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        Some(value)
    } else {
        None
    }
}
