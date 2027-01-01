pub(crate) mod catalog;
pub(crate) mod install;
pub(crate) mod inventory;
pub(crate) mod source;
pub(crate) mod store;

#[cfg(test)]
mod tests;

use std::path::PathBuf;

use anyhow::{Result, ensure};
use gpui_kit::{App, AppContext, Global, Window};

use crate::editor::keymap::{EditorModeProfile, activate_editor_profile};
use catalog::TargetOs;
use install::{BindingDisposition, PreparedBindings};
use inventory::Inventory;
use store::{KeymapStore, SavedProfile};

#[derive(Default)]
pub(crate) struct ActiveProfile {
    pub label: Option<String>,
    pub startup_error: Option<String>,
    generation: u64,
}

impl Global for ActiveProfile {}

pub(crate) fn report_active(profile: Option<&SavedProfile>, cx: &mut App) {
    let generation = cx.try_global::<ActiveProfile>().map_or(0, |active| active.generation).wrapping_add(1);
    let label = profile.map(|profile| format!("{} · {}", profile.choice.os.label(), profile.choice.base.label()));
    cx.set_global(ActiveProfile { label, startup_error: None, generation });
}

pub(crate) fn restore_startup(directory: PathBuf, window: &mut Window, cx: &mut App) {
    if cx.try_global::<ActiveProfile>().is_some() { return }
    cx.set_global(ActiveProfile::default());
    let load = cx.background_spawn(async move {
        let store = KeymapStore::new(&directory)?;
        let profile = store.read()?.and_then(|state| state.active);
        Ok::<_, anyhow::Error>(profile.map(|profile| {
            let inventory = Inventory::build(&profile.bundle, profile.choice);
            (profile, inventory)
        }))
    });
    window.spawn(cx, async move |cx| {
        let saved = load.await;
        let _ = cx.update(|window, cx| {
            if cx.global::<ActiveProfile>().generation != 0 { return }
            let restore = || -> Result<()> {
                let Some((profile, inventory)) = saved? else { return Ok(()) };
                ensure!(profile.choice.os == TargetOs::host(), "Saved keymap targets another platform");
                let mut prepared = install::prepare(&inventory.candidates(), profile.choice.include_revers_defaults, cx)?;
                ensure!(profile.commands == command_digest(&prepared), "Saved keymap commands need a new review");
                ensure!(install::apply(&mut prepared, window, cx, || Ok(()))? == install::ApplyState::Applied,
                    "Finish the pending key sequence before reapplying the saved profile");
                activate_editor_profile(EditorModeProfile::from_choice(&profile.choice), profile.bundle.editor_clipboard(), cx);
                report_active(Some(&profile), cx);
                Ok(())
            };
            if let Err(error) = restore() {
                cx.set_global(ActiveProfile { startup_error: Some(format!("{error:#}")), ..ActiveProfile::default() });
            }
        });
    }).detach();
}

pub(crate) fn command_digest(prepared: &PreparedBindings) -> String {
    let mut hasher = blake3::Hasher::new();
    for row in prepared.outcomes() {
        let tag = match row.outcome {
            BindingDisposition::Bound { confirmation: false } => 0,
            BindingDisposition::Bound { confirmation: true } => 1,
            BindingDisposition::Null => 2,
            BindingDisposition::Unbind => 3,
            BindingDisposition::Unsupported(_) => 4,
        };
        hasher.update(row.origin.source.path().as_bytes());
        hasher.update(&[0]);
        hasher.update(&(row.origin.section as u64).to_le_bytes());
        hasher.update(&(row.origin.order as u64).to_le_bytes());
        hasher.update(&[tag]);
        hasher.update(row.canonical.unwrap_or_default().as_bytes());
        hasher.update(&[0]);
    }
    hasher.finalize().to_hex().to_string()
}
