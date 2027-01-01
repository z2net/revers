use std::{borrow::Cow, path::Path, sync::LazyLock};

use gpui_kit::{AssetSource, SharedString};
use rust_embed::RustEmbed;
use serde_json::Value;

gpui_kit::assets::icon_assets!(StatusAssets, [Bug, Terminal]);

#[derive(RustEmbed)]
#[folder = "assets/fantasticons/"]
struct FantastIcons;

static ICON_THEME: LazyLock<Value> = LazyLock::new(|| {
    let theme: Value = serde_json::from_str(include_str!(
        "../assets/fantasticons/icon_themes/fantasticons-icon-theme.json"
    )).expect("bundled FantastIcons theme must parse");
    theme.get("themes").and_then(|themes| themes.get(0)).cloned().expect("bundled FantastIcons dark theme")
});

#[derive(Clone, Copy, Default)]
pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> gpui_kit::Result<Option<Cow<'static, [u8]>>> {
        if let Some(path) = path.strip_prefix("./icons/") {
            return Ok(FantastIcons::get(&format!("icons/{path}")).map(|asset| asset.data));
        }
        if let Some(asset) = StatusAssets.load(path)? {
            return Ok(Some(asset));
        }
        gpui_kit::assets::Assets.load(path)
    }

    fn list(&self, path: &str) -> gpui_kit::Result<Vec<SharedString>> {
        if path.starts_with("./") {
            return Ok(FantastIcons::iter().filter_map(|asset| {
                let path_name = format!("./{asset}");
                (path_name.starts_with(path) && asset.starts_with("icons/")).then(|| path_name.into())
            }).collect());
        }
        let mut paths = gpui_kit::assets::Assets.list(path)?;
        paths.extend(StatusAssets.list(path)?);
        Ok(paths)
    }
}

pub(crate) fn file_icon(path: &Path) -> &'static str {
    let name = path.file_name().and_then(|name| name.to_str()).unwrap_or_default();
    let stems = &ICON_THEME["file_stems"];
    let suffixes = &ICON_THEME["file_suffixes"];
    let mut parts = name.split('.');
    let stem = parts.next().unwrap_or_default();
    let file_type = stems.get(name).and_then(Value::as_str)
        .or_else(|| {
            name.match_indices('.').filter_map(|(offset, _)| {
                let suffix = &name[offset + 1..];
                suffixes.get(suffix).or_else(|| suffixes.get(suffix.to_ascii_lowercase()))
            }).find_map(Value::as_str)
        })
        .or_else(|| stems.get(stem).and_then(Value::as_str))
        .unwrap_or("default");
    ICON_THEME["file_icons"][file_type]["path"].as_str().unwrap_or("./icons/_file.svg")
}

pub(crate) fn folder_icon(path: &Path, expanded: bool) -> &'static str {
    let name = path.file_name().and_then(|name| name.to_str()).unwrap_or_default();
    let state = if expanded { "expanded" } else { "collapsed" };
    ICON_THEME["named_directory_icons"][name][state].as_str()
        .or_else(|| ICON_THEME["directory_icons"][state].as_str())
        .unwrap_or(if expanded { "./icons/folder_open.svg" } else { "./icons/folder.svg" })
}
