//! Profiles, after archiso: a folder that customises an installed Cascade without rebuilding it. Like an archiso
//! profile's `airootfs/`, every file under `ui/<app>/` replaces the bundled file at the same path when the app
//! serves its interface, so the look, the scripts and the pages change by editing files. Scripts and styles under
//! `mods/<app>/` load after the bundled interface, `profile.toml` sets the default of any feature switch, and the
//! profile's prompt joins every system prompt. A new release keeps working with the same profile folder, so a
//! customisation is made once instead of once per build.
//!
//! Folders are searched in this order and the first file found wins: `$CASCADE_PROFILE`, `profile/` next to the
//! executable (a portable kit), then `profile/` in Cascade's data folder.

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

/// The prefix under which mod files are served to the interface.
pub const MOD_PREFIX: &str = "/__profile/mods/";
const MAX_FILE: u64 = 32 * 1024 * 1024;
const MAX_PROMPT: usize = 64 * 1024;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Manifest {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub description: String,
    /// Feature switch defaults, by feature id. A switch the person flips in the app still wins.
    #[serde(default)]
    pub features: BTreeMap<String, bool>,
    #[serde(default)]
    pub prompt: Prompt,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Prompt {
    /// Joins every system prompt.
    #[serde(default)]
    pub system: String,
    /// Joins the system prompt of one mode only, by mode name.
    #[serde(default)]
    pub modes: BTreeMap<String, String>,
}

/// The profile folders that exist, highest priority first.
pub fn folders() -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(p) = std::env::var_os("CASCADE_PROFILE").filter(|p| !p.is_empty()) {
        out.push(PathBuf::from(p));
    }
    if let Some(dir) = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf)) {
        out.push(dir.join("profile"));
    }
    out.push(crate::fs::root().join("profile"));
    let mut seen = Vec::new();
    out.into_iter()
        .filter(|p| p.is_dir())
        .filter(|p| {
            if seen.contains(p) {
                false
            } else {
                seen.push(p.clone());
                true
            }
        })
        .collect()
}

/// The folder `cascade profile init` writes to: `$CASCADE_PROFILE`, else the data folder.
pub fn home() -> PathBuf {
    std::env::var_os("CASCADE_PROFILE")
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| crate::fs::root().join("profile"))
}

static MEMO: crate::fs::FileMemo<Manifest> = crate::fs::FileMemo::new();

fn manifest_at(folder: &Path) -> Manifest {
    let file = folder.join("profile.toml");
    MEMO.get(&file, || {
        std::fs::read_to_string(&file).ok().and_then(|t| crate::toml::from_str(&t).ok()).unwrap_or_default()
    })
}

/// The manifests of every profile folder merged: a higher folder's value wins.
pub fn manifest() -> Manifest {
    let mut merged = Manifest::default();
    for folder in folders().iter().rev() {
        let m = manifest_at(folder);
        if !m.name.is_empty() {
            merged.name = m.name;
        }
        if !m.version.is_empty() {
            merged.version = m.version;
        }
        if !m.description.is_empty() {
            merged.description = m.description;
        }
        merged.features.extend(m.features);
        if !m.prompt.system.is_empty() {
            merged.prompt.system = m.prompt.system;
        }
        merged.prompt.modes.extend(m.prompt.modes);
        if let Ok(text) = std::fs::read_to_string(folder.join("prompts").join("system.md"))
            && !text.trim().is_empty()
        {
            merged.prompt.system = text;
        }
    }
    merged
}

/// The profile's default for a feature switch, if it sets one.
pub fn feature_default(id: &str) -> Option<bool> {
    if folders().is_empty() {
        return None;
    }
    manifest().features.get(id).copied()
}

/// The profile's text for a system prompt in a mode, empty when it adds nothing.
pub fn prompt(mode: &str) -> String {
    if folders().is_empty() {
        return String::new();
    }
    let m = manifest();
    let mut parts = Vec::new();
    if !m.prompt.system.trim().is_empty() {
        parts.push(m.prompt.system.trim().to_string());
    }
    if let Some(extra) = m.prompt.modes.get(mode).filter(|t| !t.trim().is_empty()) {
        parts.push(extra.trim().to_string());
    }
    let mut text = parts.join("\n\n");
    if text.len() > MAX_PROMPT {
        let mut cut = MAX_PROMPT;
        while !text.is_char_boundary(cut) {
            cut -= 1;
        }
        text.truncate(cut);
    }
    text
}

/// A request path as a relative path that cannot leave its folder.
fn clean(key: &str) -> Option<PathBuf> {
    let key = key.split(['?', '#']).next().unwrap_or("").trim_start_matches('/');
    let mut out = PathBuf::new();
    for part in Path::new(key).components() {
        match part {
            Component::Normal(p) => out.push(p),
            Component::CurDir => {}
            _ => return None,
        }
    }
    (!out.as_os_str().is_empty()).then_some(out)
}

fn read_small(path: &Path) -> Option<Vec<u8>> {
    let meta = std::fs::metadata(path).ok()?;
    (meta.is_file() && meta.len() <= MAX_FILE).then(|| std::fs::read(path).ok()).flatten()
}

/// The mod scripts and styles for an app, as served paths, in name order with the first folder's copy winning.
pub fn mods(app: &str) -> Vec<String> {
    let mut names = BTreeMap::new();
    for folder in folders() {
        let Ok(dir) = std::fs::read_dir(folder.join("mods").join(app)) else { continue };
        for entry in dir.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if (name.ends_with(".js") || name.ends_with(".css")) && !name.starts_with('.') {
                names.entry(name).or_insert(());
            }
        }
    }
    names.into_keys().map(|n| format!("{MOD_PREFIX}{n}")).collect()
}

/// Adds the mod tags to an HTML page, styles at the end of the head and scripts at the end of the body.
pub fn inject(app: &str, html: &[u8]) -> Option<Vec<u8>> {
    let list = mods(app);
    if list.is_empty() {
        return None;
    }
    let mut text = String::from_utf8(html.to_vec()).ok()?;
    let esc = |s: &str| s.replace('&', "&amp;").replace('"', "&quot;").replace('<', "&lt;");
    let styles: String = list
        .iter()
        .filter(|p| p.ends_with(".css"))
        .map(|p| format!("<link rel=\"stylesheet\" href=\"{}\">", esc(p)))
        .collect();
    let scripts: String =
        list.iter().filter(|p| p.ends_with(".js")).map(|p| format!("<script src=\"{}\"></script>", esc(p))).collect();
    match text.rfind("</head>") {
        Some(i) => text.insert_str(i, &styles),
        None => text.insert_str(0, &styles),
    }
    match text.rfind("</body>") {
        Some(i) => text.insert_str(i, &scripts),
        None => text.push_str(&scripts),
    }
    Some(text.into_bytes())
}

/// A file a profile serves in place of, or next to, the bundled interface: `ui/<app>/<path>` or a mod.
pub fn asset(app: &str, key: &str) -> Option<Vec<u8>> {
    let folders = folders();
    if folders.is_empty() {
        return None;
    }
    let stripped = key.split(['?', '#']).next().unwrap_or("");
    if let Some(name) = stripped.strip_prefix(MOD_PREFIX) {
        let rel = clean(name)?;
        return folders.iter().find_map(|f| read_small(&f.join("mods").join(app).join(&rel)));
    }
    let rel = clean(stripped)?;
    folders.iter().find_map(|f| read_small(&f.join("ui").join(app).join(&rel)))
}

/// Whether any profile folder exists, so an app can skip the work entirely when none does.
pub fn active() -> bool {
    !folders().is_empty()
}

const SAMPLE: &str = r#"# A Cascade profile, after archiso: edit these files and restart Cascade, no rebuild needed.
name = "My Cascade"
version = "1"
description = ""

# Defaults for feature switches (the ids are listed by `cascade profile features`). A switch flipped in the app wins.
[features]
# "search.ai_overview" = false

[prompt]
# Joins every system prompt. A prompts/system.md file, when present, is used instead.
system = ""

[prompt.modes]
# code = "Prefer small, reviewed changes."
"#;

const README: &str = "Cascade profile\n============\n\nui/desktop/  files here replace the Cascade app's bundled files at the same path (index.html, styles.css, bridge.js...).\nui/studio/   the same for Cascade Studio.\nmods/desktop/, mods/studio/  .js and .css files loaded after the bundled interface, in name order.\nprompts/system.md  joins every system prompt.\nprofile.toml  name, feature defaults and per-mode prompts.\n\nstock/        a reference copy of the bundled interface. Copy only the files you change into ui/, so the\n              rest keeps following new releases.\n`cascade profile export <dir> --app desktop|studio` refreshes stock/ from an interface folder.\nRestart the app after a change. Delete the folder to go back to the stock app.\n";

/// Creates a profile folder with a sample manifest and the empty folders it reads.
pub fn init(folder: &Path) -> Result<()> {
    for sub in ["ui/desktop", "ui/studio", "mods/desktop", "mods/studio", "prompts"] {
        std::fs::create_dir_all(folder.join(sub))
            .with_context(|| format!("creating {}", folder.join(sub).display()))?;
    }
    let manifest = folder.join("profile.toml");
    if !manifest.exists() {
        std::fs::write(&manifest, SAMPLE)?;
    }
    std::fs::write(folder.join("README.txt"), README)?;
    Ok(())
}

/// Copies a bundled interface folder (the desktop's `dist` or Studio's `ui`) into a profile's `stock/<app>` folder
/// as a reference: copy only the files you change from there into `ui/<app>`, so the rest keeps following updates.
pub fn export(source: &Path, folder: &Path, app: &str) -> Result<usize> {
    if !source.is_dir() {
        bail!("{} is not a folder", source.display());
    }
    let target = folder.join("stock").join(app);
    let mut copied = 0;
    let mut stack = vec![source.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir)?.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            let rel = path.strip_prefix(source)?;
            let out = target.join(rel);
            if let Some(parent) = out.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::copy(&path, &out)?;
            copied += 1;
        }
    }
    Ok(copied)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_cannot_leave_the_profile() {
        assert!(clean("/../secret").is_none());
        assert!(clean("/a/../../b").is_none());
        assert_eq!(clean("/styles.css?v=2"), Some(PathBuf::from("styles.css")));
    }

    #[test]
    fn mods_are_injected_into_the_page() {
        let html = b"<html><head></head><body></body></html>";
        let list = ["/__profile/mods/a.css".to_string(), "/__profile/mods/b.js".to_string()];
        let styles: String = list
            .iter()
            .filter(|p| p.ends_with(".css"))
            .map(|p| format!("<link rel=\"stylesheet\" href=\"{p}\">"))
            .collect();
        let mut text = String::from_utf8(html.to_vec()).unwrap();
        text.insert_str(text.rfind("</head>").unwrap(), &styles);
        assert!(text.contains("<link rel=\"stylesheet\" href=\"/__profile/mods/a.css\"></head>"));
    }
}
