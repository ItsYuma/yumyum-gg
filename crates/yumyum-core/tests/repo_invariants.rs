//! Workspace invariants for the Riot ToS boundary, crate layering, and README.

use std::fs;
use std::path::{Path, PathBuf};

const FORBIDDEN_ENDPOINTS: &[&str] = &[
    "dpm.lol",
    "api.dpm.lol",
    "app.dpm.lol",
    "/v1/champion-select/",
    "!!!!dpm-0.json",
    "stats2.u.gg",
    "u.gg/api",
    "static.bigbrain.gg",
];

const FORBIDDEN_INJECTION: &[&str] = &[
    "ReadProcessMemory",
    "WriteProcessMemory",
    "CreateRemoteThread",
    "VirtualAllocEx",
    "SetWindowsHookEx",
    "DetourAttach",
    "onnxruntime",
    "windows-ocr",
];

/// UI code must not import LCU credentials, build a Basic auth header, or call
/// the live-client port. `"Basic "` is the closed literal; `"Basic {` is the
/// `format!("Basic {encoded}")` form used to build that header.
const FORBIDDEN_UI_LCU: &[&str] = &[
    "LcuCredentials",
    "\"Basic \"",
    "\"Basic {",
    "127.0.0.1:2999",
];

const HOTKEYS: &[(&str, &str)] = &[
    ("Ctrl+G", "\"Ctrl+G\""),
    ("Ctrl+K", "\"Ctrl+K\""),
    ("Ctrl+Shift+Y", "\"Ctrl+Shift+Y\""),
    ("Tab", "VK_TAB"),
];

struct LayerRule {
    crate_name: &'static str,
    forbidden: &'static [&'static str],
    forbid_yumyum_crates: bool,
}

const LAYER_RULES: &[LayerRule] = &[
    LayerRule {
        crate_name: "yumyum-core",
        forbidden: &["gpui", "reqwest", "rusqlite", "tokio", "windows-sys"],
        forbid_yumyum_crates: true,
    },
    LayerRule {
        crate_name: "yumyum-win32",
        forbidden: &[
            "gpui",
            "reqwest",
            "rusqlite",
            "yumyum-riot",
            "yumyum-providers",
        ],
        forbid_yumyum_crates: false,
    },
    LayerRule {
        crate_name: "yumyum-storage",
        forbidden: &["gpui", "reqwest", "windows-sys", "yumyum-riot"],
        forbid_yumyum_crates: false,
    },
];

fn workspace_root() -> &'static Path {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap();
    assert!(
        root.join("Cargo.toml").is_file(),
        "workspace root is missing Cargo.toml ({})",
        root.display()
    );
    root
}

#[test]
fn riot_tos_clean_room_network_boundary() {
    let root = workspace_root();
    let files = collect(root, is_rust_source);
    assert!(!files.is_empty(), "no Rust sources under crates/");
    let hits = forbidden_hits(root, &files, FORBIDDEN_ENDPOINTS);
    assert!(
        hits.is_empty(),
        "competitor endpoints must not appear in non-comment Rust:\n{}",
        hits.join("\n")
    );
}

#[test]
fn riot_tos_no_injection_memory_read_or_ocr() {
    let root = workspace_root();
    let mut files = collect(root, is_rust_or_manifest);
    let root_manifest = root.join("Cargo.toml");
    assert!(
        root_manifest.is_file(),
        "missing {}",
        root_manifest.display()
    );
    files.push(root_manifest);
    files.sort();
    assert!(!files.is_empty(), "no sources to scan for injection APIs");
    let hits = forbidden_hits(root, &files, FORBIDDEN_INJECTION);
    assert!(
        hits.is_empty(),
        "injection, memory-read, and OCR APIs must not appear:\n{}",
        hits.join("\n")
    );
}

#[test]
fn crate_layering_boundaries() {
    let root = workspace_root();
    let mut violations = Vec::new();
    for rule in LAYER_RULES {
        let manifest = root.join("crates").join(rule.crate_name).join("Cargo.toml");
        let names = dependency_names(&read_to_string(&manifest));
        for name in names {
            if is_forbidden_dependency(rule, &name) {
                violations.push(format!("{} depends on {name}", rule.crate_name));
            }
        }
    }
    assert!(
        violations.is_empty(),
        "crate layering violated:\n{}",
        violations.join("\n")
    );
}

#[test]
fn lcu_lcd_isolation_in_ui() {
    let root = workspace_root();
    let ui = root.join("crates/yumyum-app/src/ui");
    assert!(ui.is_dir(), "missing UI dir {}", ui.display());
    let mut files = Vec::new();
    walk(&ui, &mut files, is_rust_source);
    files.sort();
    assert!(
        !files.is_empty(),
        "expected Rust sources under {}",
        ui.display()
    );

    let hits = forbidden_hits(root, &files, FORBIDDEN_UI_LCU);
    assert!(
        hits.is_empty(),
        "UI must not import LCU credentials, build a Basic auth header, or call 127.0.0.1:2999:\n{}",
        hits.join("\n")
    );

    let lcu = read_to_string(&root.join("crates/yumyum-riot/src/lcu.rs"));
    let compact = without_whitespace(debug_impl_body(&lcu));
    assert!(
        compact.contains(".field(\"token\",&\"<redacted>\")"),
        "LcuCredentials Debug must redact token as \"<redacted>\""
    );
}

#[test]
fn readme_integrity() {
    let root = workspace_root();
    let readme = read_to_string(&root.join("README.md"));
    let mut problems = Vec::new();

    let links = relative_links(&readme);
    assert!(
        !links.is_empty(),
        "README.md should contain relative file or image links"
    );
    for link in links {
        let path = root.join(link.trim_start_matches("./"));
        if !path.exists() {
            problems.push(format!("missing link {link} ({})", path.display()));
        }
    }

    let documented = without_whitespace(&readme);
    let hotkeys = read_to_string(&root.join("crates/yumyum-win32/src/hotkeys.rs"));
    for (documented_chord, registered) in HOTKEYS {
        if !documented.contains(documented_chord) {
            problems.push(format!("README.md should document {documented_chord}"));
        }
        if !hotkeys.contains(registered) {
            problems.push(format!(
                "crates/yumyum-win32/src/hotkeys.rs should register {registered}"
            ));
        }
    }

    assert!(
        problems.is_empty(),
        "README integrity failed:\n{}",
        problems.join("\n")
    );
}

#[test]
fn agent_docs_stay_minimal_and_links_resolve() {
    const MAX_AGENTS_MD_BYTES: usize = 4096;
    let root = workspace_root();
    let agents_path = root.join("AGENTS.md");
    assert!(agents_path.is_file(), "root AGENTS.md must exist");
    let agents_text = read_to_string(&agents_path);
    assert!(
        agents_text.len() <= MAX_AGENTS_MD_BYTES,
        "AGENTS.md is {} bytes (limit {MAX_AGENTS_MD_BYTES}); enforce rules in tests/lints instead of prose",
        agents_text.len()
    );
    assert!(
        !root.join("skills-lock.json").exists(),
        "skills-lock.json must not exist in this Rust workspace"
    );

    let mut problems = Vec::new();
    for link in relative_links(&agents_text) {
        let target = link.split('#').next().unwrap_or(&link);
        if target.is_empty() {
            continue;
        }
        let path = root.join(target.trim_start_matches("./"));
        if !path.exists() {
            problems.push(format!("AGENTS.md broken link: {link}"));
        }
    }

    let agents_dir = root.join(".agents");
    if agents_dir.is_dir() {
        let mut files = Vec::new();
        walk(&agents_dir, &mut files, |_| true);
        for file in files {
            let ext = file.extension().and_then(|e| e.to_str()).unwrap_or("");
            if matches!(ext, "tsx" | "jsx" | "ts" | "mjs" | "cjs" | "css") {
                problems.push(format!(
                    "foreign web skill artifact under .agents: {}",
                    display_path(root, &file)
                ));
            }
            if ext.eq_ignore_ascii_case("md") {
                let dir = file.parent().unwrap_or(root);
                let text = read_to_string(&file);
                for link in relative_links(&text) {
                    let target = link.split('#').next().unwrap_or(&link);
                    if target.is_empty() {
                        continue;
                    }
                    let target_path = dir.join(target.trim_start_matches("./"));
                    if !target_path.exists() {
                        problems.push(format!(
                            "{}: broken link {link}",
                            display_path(root, &file)
                        ));
                    }
                }
            }
        }
    }

    assert!(
        problems.is_empty(),
        "agent doc hygiene failed:\n{}",
        problems.join("\n")
    );
}

#[test]
fn comment_lines_do_not_hide_code() {
    let source = [
        "/// stats2.u.gg in a doc comment",
        "// dpm.lol historical note",
        "//! api.dpm.lol",
        "let endpoint = \"app.dpm.lol\";",
        "let trailing = 1; // static.bigbrain.gg",
    ]
    .join("\n");
    let hits = line_hits(
        Path::new("."),
        Path::new("scan.rs"),
        &source,
        FORBIDDEN_ENDPOINTS,
    );
    assert!(
        hits.iter()
            .all(|hit| hit.contains(":4:") || hit.contains(":5:")),
        "{hits:?}"
    );
    assert!(
        hits.iter().any(|hit| hit.ends_with("app.dpm.lol")),
        "{hits:?}"
    );
    assert!(
        hits.iter().any(|hit| hit.ends_with("static.bigbrain.gg")),
        "{hits:?}"
    );
}

#[test]
fn dependency_sections_ignore_comments_dev_deps_and_continuations() {
    let toml = r#"
[package]
name = "example"

[dependencies]
# gpui.workspace = true
anyhow.workspace = true
reqwest = "0.12" # inline comment stays a dependency
windows-sys = { workspace = true, features = [
    "Win32_UI_Controls",
] }
renamed = { package = "tokio" }
quoted = "keep#hash"

[dev-dependencies]
rusqlite.workspace = true

[target.'cfg(windows)'.dependencies]
yumyum-core.workspace = true

[target."cfg(windows)".dependencies]
yumyum-win32.workspace = true
"#;
    assert_eq!(
        dependency_names(toml).join(","),
        "anyhow,reqwest,windows-sys,renamed,tokio,quoted,yumyum-core,yumyum-win32"
    );
}

fn collect(root: &Path, include: fn(&Path) -> bool) -> Vec<PathBuf> {
    let crates = root.join("crates");
    let mut files = Vec::new();
    walk(&crates, &mut files, include);
    files.sort();
    files
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>, include: fn(&Path) -> bool) {
    let entries = fs::read_dir(dir).unwrap_or_else(|err| panic!("read {}: {err}", dir.display()));
    for entry in entries {
        let entry = entry.unwrap_or_else(|err| panic!("read entry in {}: {err}", dir.display()));
        let path = entry.path();
        if path.is_dir() {
            walk(&path, out, include);
        } else if path.is_file() && include(&path) {
            out.push(path);
        }
    }
}

fn is_rust_source(path: &Path) -> bool {
    !is_this_test(path) && has_extension(path, "rs")
}

fn is_rust_or_manifest(path: &Path) -> bool {
    if is_this_test(path) {
        return false;
    }
    is_cargo_manifest(path) || has_extension(path, "rs")
}

fn is_this_test(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|name| name == "repo_invariants.rs")
}

fn is_cargo_manifest(path: &Path) -> bool {
    path.file_name().is_some_and(|name| name == "Cargo.toml")
}

fn has_extension(path: &Path, extension: &str) -> bool {
    path.extension()
        .is_some_and(|found| found.eq_ignore_ascii_case(extension))
}

fn forbidden_hits(root: &Path, files: &[PathBuf], needles: &[&str]) -> Vec<String> {
    let mut hits = Vec::new();
    for path in files {
        let source = read_to_string(path);
        hits.extend(line_hits(root, path, &source, needles));
    }
    hits
}

fn line_hits(root: &Path, path: &Path, source: &str, needles: &[&str]) -> Vec<String> {
    let mut hits = Vec::new();
    for (index, line) in source.lines().enumerate() {
        if is_pure_comment(line) {
            continue;
        }
        for needle in needles {
            if line.contains(needle) {
                hits.push(format!(
                    "{}:{}: {needle}",
                    display_path(root, path),
                    index + 1
                ));
            }
        }
    }
    hits
}

fn is_pure_comment(line: &str) -> bool {
    line.trim_start().starts_with("//")
}

fn display_path(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .display()
        .to_string()
}

fn read_to_string(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_else(|err| panic!("read {}: {err}", path.display()))
}

fn without_whitespace(text: &str) -> String {
    text.chars().filter(|ch| !ch.is_whitespace()).collect()
}

fn debug_impl_body(source: &str) -> &str {
    let start = source
        .find("Debug for LcuCredentials")
        .expect("LcuCredentials must implement Debug");
    let after = &source[start..];
    let end = after.find("\nimpl ").unwrap_or(after.len());
    &after[..end]
}

fn relative_links(readme: &str) -> Vec<String> {
    let mut links = Vec::new();
    collect_delimited(readme, "src=\"", '"', &mut links);
    collect_delimited(readme, "](", ')', &mut links);
    links
}

fn collect_delimited(text: &str, prefix: &str, end: char, links: &mut Vec<String>) {
    let mut rest = text;
    while let Some(index) = rest.find(prefix) {
        let after = &rest[index + prefix.len()..];
        let Some(end_index) = after.find(end) else {
            break;
        };
        remember_link(links, &after[..end_index]);
        rest = &after[end_index + end.len_utf8()..];
    }
}

fn remember_link(links: &mut Vec<String>, raw: &str) {
    let raw = raw.trim();
    if raw.is_empty() || is_external_or_anchor(raw) {
        return;
    }
    let path = raw.split_whitespace().next().unwrap_or(raw);
    let path = path.trim_matches(|ch| ch == '<' || ch == '>');
    if path.is_empty() || is_external_or_anchor(path) {
        return;
    }
    links.push(path.to_string());
}

fn is_external_or_anchor(link: &str) -> bool {
    link.starts_with("http://") || link.starts_with("https://") || link.starts_with('#')
}

fn is_forbidden_dependency(rule: &LayerRule, name: &str) -> bool {
    rule.forbidden.contains(&name) || (rule.forbid_yumyum_crates && name.starts_with("yumyum-"))
}

fn dependency_names(toml: &str) -> Vec<String> {
    let mut names = Vec::new();
    let mut in_dependencies = false;
    let mut brace_depth = 0_i32;

    for raw_line in toml.lines() {
        let line = strip_toml_comment(raw_line).trim();
        if line.is_empty() {
            continue;
        }
        if brace_depth == 0 && is_section_header(line) {
            in_dependencies = is_dependency_section(line);
            continue;
        }
        if in_dependencies
            && brace_depth == 0
            && let Some(name) = dependency_key(line)
        {
            push_unique(&mut names, name);
        }
        if in_dependencies && let Some(name) = package_rename(line) {
            push_unique(&mut names, name);
        }
        brace_depth = (brace_depth + brace_delta(line)).max(0);
    }

    names
}

fn is_section_header(line: &str) -> bool {
    line.starts_with('[') && line.ends_with(']') && !line.contains('=')
}

fn is_dependency_section(header: &str) -> bool {
    matches!(
        header,
        "[dependencies]"
            | "[target.'cfg(windows)'.dependencies]"
            | "[target.\"cfg(windows)\".dependencies]"
    )
}

fn dependency_key(line: &str) -> Option<&str> {
    let (raw_key, _) = line.split_once('=')?;
    let key = raw_key.trim().trim_matches(|ch| ch == '"' || ch == '\'');
    if key.is_empty()
        || !key
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.'))
    {
        return None;
    }
    let name = key.split('.').next()?;
    if name.is_empty() { None } else { Some(name) }
}

fn package_rename(line: &str) -> Option<&str> {
    let index = line.find("package")?;
    if index > 0 {
        let before = line[..index].chars().next_back()?;
        if before.is_ascii_alphanumeric() || before == '_' || before == '-' {
            return None;
        }
    }
    let after = line[index + "package".len()..].trim_start();
    let after = after.strip_prefix('=')?.trim_start();
    let mut chars = after.chars();
    let quote = chars.next()?;
    if quote != '"' && quote != '\'' {
        return None;
    }
    let rest = chars.as_str();
    let end = rest.find(quote)?;
    let name = &rest[..end];
    if name.is_empty() { None } else { Some(name) }
}

fn push_unique(names: &mut Vec<String>, name: &str) {
    if !names.iter().any(|existing| existing == name) {
        names.push(name.to_string());
    }
}

fn brace_delta(line: &str) -> i32 {
    let mut delta = 0_i32;
    for ch in line.chars() {
        match ch {
            '{' => delta += 1,
            '}' => delta -= 1,
            _ => {}
        }
    }
    delta
}

fn strip_toml_comment(line: &str) -> &str {
    let mut in_string = false;
    let mut escaped = false;
    for (index, ch) in line.char_indices() {
        if in_string {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        match ch {
            '"' => in_string = true,
            '#' => return &line[..index],
            _ => {}
        }
    }
    line
}
