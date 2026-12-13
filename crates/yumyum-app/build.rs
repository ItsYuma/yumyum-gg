use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-env-changed=GITHUB_SHA");
    println!("cargo:rerun-if-env-changed=YUMYUM_GIT_SHA");
    watch_git_head();
    embed_windows_icon();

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

/// Embeds `assets/yumbao-icon.ico` as Win32 icon resource ID 1 so Explorer, the
/// taskbar, and `gpui_platform_windows::load_icon()` all pick it up.
fn embed_windows_icon() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows")
        || std::env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc")
    {
        return;
    }

    let manifest_dir = PathBuf::from(
        std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR is set by Cargo"),
    );
    let ico_path = manifest_dir.join("../../assets/yumbao-icon.ico");
    println!("cargo:rerun-if-changed={}", ico_path.display());

    let ico = std::fs::read(&ico_path)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", ico_path.display()));
    let res = build_icon_res(&ico);

    let out_dir = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR is set by Cargo"));
    let res_path = out_dir.join("yumyum-icon.res");
    std::fs::write(&res_path, res)
        .unwrap_or_else(|err| panic!("failed to write {}: {err}", res_path.display()));

    println!("cargo:rustc-link-arg-bin=yumyum-gg={}", res_path.display());
}

fn build_icon_res(ico: &[u8]) -> Vec<u8> {
    assert!(ico.len() >= 6, "icon.ico is truncated");
    let reserved = u16::from_le_bytes([ico[0], ico[1]]);
    let ico_type = u16::from_le_bytes([ico[2], ico[3]]);
    let count = u16::from_le_bytes([ico[4], ico[5]]) as usize;
    assert!(
        reserved == 0 && ico_type == 1 && count > 0,
        "icon.ico has an invalid header"
    );
    assert!(
        ico.len() >= 6 + count * 16,
        "icon.ico directory is truncated"
    );

    let mut res = Vec::with_capacity(ico.len() + 512);
    // Standard 32-byte Win32 .res file header (null resource entry).
    write_res_header(&mut res, 0, 0, 0, 0, 0);

    let mut group = Vec::with_capacity(6 + count * 14);
    group.extend_from_slice(&0u16.to_le_bytes());
    group.extend_from_slice(&1u16.to_le_bytes());
    group.extend_from_slice(&(count as u16).to_le_bytes());

    for i in 0..count {
        let entry = &ico[6 + i * 16..6 + (i + 1) * 16];
        let bytes_in_res = u32::from_le_bytes([entry[8], entry[9], entry[10], entry[11]]) as usize;
        let image_offset =
            u32::from_le_bytes([entry[12], entry[13], entry[14], entry[15]]) as usize;
        let image = ico
            .get(image_offset..image_offset + bytes_in_res)
            .expect("icon.ico image slice out of bounds");

        let icon_id = (i + 1) as u16;
        // RT_ICON = 3
        write_res_entry(&mut res, 3, icon_id, image);

        // GRPICONDIRENTRY: first 12 bytes match ICONDIRENTRY, followed by u16 resource id.
        group.extend_from_slice(&entry[..12]);
        group.extend_from_slice(&icon_id.to_le_bytes());
    }

    // RT_GROUP_ICON = 14, resource ID = 1
    write_res_entry(&mut res, 14, 1, &group);
    res
}

fn write_res_entry(out: &mut Vec<u8>, res_type: u16, res_id: u16, data: &[u8]) {
    write_res_header(out, data.len() as u32, res_type, res_id, 0x1030, 0x0409);
    out.extend_from_slice(data);
    while !out.len().is_multiple_of(4) {
        out.push(0);
    }
}

fn write_res_header(
    out: &mut Vec<u8>,
    data_size: u32,
    res_type: u16,
    res_id: u16,
    memory_flags: u16,
    language_id: u16,
) {
    out.extend_from_slice(&data_size.to_le_bytes());
    out.extend_from_slice(&32u32.to_le_bytes()); // HeaderSize
    out.extend_from_slice(&0xFFFFu16.to_le_bytes());
    out.extend_from_slice(&res_type.to_le_bytes());
    out.extend_from_slice(&0xFFFFu16.to_le_bytes());
    out.extend_from_slice(&res_id.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes()); // DataVersion
    out.extend_from_slice(&memory_flags.to_le_bytes());
    out.extend_from_slice(&language_id.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes()); // Version
    out.extend_from_slice(&0u32.to_le_bytes()); // Characteristics
}
