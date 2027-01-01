mod render;

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use anyhow::{Context as _, Result, ensure};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::*;
use tokio::sync::oneshot;

use crate::editor::keymap::{ClipboardPolicy, EditorModeProfile, activate_editor_profile};
use crate::keymaps::catalog::{ProfileChoice, SourceId, TargetOs, ZedBase};
use crate::keymaps::install::{self, ApplyState, BindingDisposition, BindingOutcome, PreparedBindings};
use crate::keymaps::inventory::{Inventory, InventoryRow, RowDisposition};
use crate::keymaps::source::{KeyboardSettings, SourceBundle, read_keyboard_settings, read_user_keymap};
use crate::keymaps::store::{KeymapStore, OfficialCache, PreparedWrite, SavedProfile, SavedProfiles};
use crate::keymaps::command_digest;

enum OpenInput { Directory, Settings, Keymap }

#[derive(Clone, Copy, PartialEq, Eq)]
enum BindingFilter { Available, Unavailable, Inactive, Overrides, Preview }

impl BindingFilter {
    const ALL: [Self; 5] = [Self::Available, Self::Unavailable, Self::Inactive, Self::Overrides, Self::Preview];

    fn label(self) -> &'static str {
        match self {
            Self::Available => "Prepared",
            Self::Unavailable => "Unavailable",
            Self::Inactive => "Inactive",
            Self::Overrides => "Null / unbind",
            Self::Preview => "Preview only",
        }
    }
}

enum Outcome {
    Stored(Option<SavedProfiles>),
    Bundle(SourceBundle),
    Settings(KeyboardSettings),
    UserKeymap(String),
    Inventory(Inventory),
    DamagedOfficialCache(String),
    Cancelled,
}

pub(super) struct KeymapsPage {
    store: Option<KeymapStore>,
    observed: Option<Arc<SavedProfiles>>,
    loaded: bool,
    bundle: SourceBundle,
    choice: ProfileChoice,
    inventory: Inventory,
    prepared: Option<PreparedBindings>,
    outcome_index: BTreeMap<(SourceId, usize, usize), usize>,
    search: Entity<InputState>,
    source: Option<SourceId>,
    disposition_filter: Option<BindingFilter>,
    visible: Vec<usize>,
    inspected: Option<usize>,
    partial: bool,
    status: Option<String>,
    busy: bool,
    revision: u64,
    network_cancel: Option<oneshot::Sender<()>>,
    damaged_official_cache: bool,
    _search: Subscription,
}

impl KeymapsPage {
    pub(super) fn new(directory: Option<&Path>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Find key, action, or context"));
        let observed_search = cx.subscribe(&search, |this, _, event, cx| {
            if matches!(event, InputEvent::Change) { this.filter(cx) }
        });
        let bundle = SourceBundle::default();
        let choice = ProfileChoice::default();
        let (store, status) = match directory.map(KeymapStore::new).transpose() {
            Ok(Some(store)) => (Some(store), None),
            Ok(None) => (None, Some("No writable settings location is available.".into())),
            Err(error) => (None, Some(error.to_string())),
        };
        Self { store, observed: None, loaded: false, inventory: Inventory::build(&bundle, choice), bundle, choice,
            prepared: None, outcome_index: BTreeMap::new(), search, source: None, disposition_filter: None, visible: Vec::new(),
            inspected: None, partial: false,
            status, busy: false, revision: 0, network_cancel: None, damaged_official_cache: false, _search: observed_search }
    }

    pub(super) fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(store) = self.store.clone() else { return };
        let task = cx.background_spawn(async move { Ok(Outcome::Stored(store.read()?)) });
        self.run(task, window, cx);
    }

    fn run(&mut self, work: Task<Result<Outcome>>, window: &mut Window, cx: &mut Context<Self>) {
        self.revision = self.revision.wrapping_add(1);
        self.busy = true;
        self.status = None;
        let revision = self.revision;
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.revision != revision { return }
                this.busy = false;
                this.network_cancel = None;
                match result {
                    Ok(outcome) => if let Err(error) = this.deliver(outcome, window, cx) {
                        this.status = Some(format!("{error:#}"));
                    },
                    Err(error) => this.status = Some(format!("{error:#}")),
                }
                cx.notify();
            });
        }).detach();
        cx.notify();
    }

    fn deliver(&mut self, outcome: Outcome, window: &mut Window, cx: &mut Context<Self>) -> Result<()> {
        match outcome {
            Outcome::Stored(profiles) => {
                self.loaded = true;
                self.adopt_active(profiles.as_ref());
                self.observed = profiles.map(Arc::new);
                self.rebuild(window, cx);
            }
            Outcome::Bundle(mut bundle) => {
                if matches!(bundle.kind, Some(crate::keymaps::source::SourceKind::Official { .. })) {
                    self.damaged_official_cache = false;
                }
                bundle.user_keymap = self.bundle.user_keymap.clone();
                bundle.settings = self.bundle.settings.clone();
                bundle.validate()?;
                self.bundle = bundle;
                self.rebuild(window, cx);
            }
            Outcome::Settings(settings) => {
                settings.apply(&mut self.choice);
                self.bundle.settings = Some(settings);
                self.rebuild(window, cx);
            }
            Outcome::UserKeymap(text) => {
                self.bundle.user_keymap = Some(text);
                self.rebuild(window, cx);
            }
            Outcome::Inventory(inventory) => {
                self.inventory = inventory;
                self.prepare_inventory(cx)?;
                self.filter(cx);
            }
            Outcome::DamagedOfficialCache(error) => {
                self.damaged_official_cache = true;
                self.status = Some(format!("Official keymap cache is damaged: {error}"));
            }
            Outcome::Cancelled => {}
        }
        Ok(())
    }

    fn adopt_active(&mut self, profiles: Option<&SavedProfiles>) {
        if let Some(profile) = profiles.and_then(|profiles| profiles.active.as_ref()) {
            self.bundle = profile.bundle.clone();
            self.choice = profile.choice;
        } else {
            self.bundle = SourceBundle::default();
            self.choice = if profiles.is_some() {
                ProfileChoice { base: ZedBase::None, ..ProfileChoice::default() }
            } else {
                ProfileChoice::default()
            };
        }
    }

    fn rebuild(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.prepared = None;
        self.outcome_index.clear();
        self.partial = false;
        self.inspected = None;
        self.source = None;
        let bundle = self.bundle.clone();
        let choice = self.choice;
        let worker = cx.background_spawn(async move { Ok(Outcome::Inventory(Inventory::build(&bundle, choice))) });
        self.run(worker, window, cx);
    }

    fn fetch_official(&mut self, force: bool, window: &mut Window, cx: &mut Context<Self>) {
        let store = self.store.clone();
        let (cancel, mut stopped) = oneshot::channel();
        let (send, receive) = async_channel::bounded(1);
        let worker = std::thread::Builder::new().name("revers-keymap-import".into()).spawn(move || {
            let result = (|| -> Result<Outcome> {
                if !force && let Some(store) = &store {
                    match store.official()? {
                        OfficialCache::Ready(cached) => return Ok(Outcome::Bundle(cached)),
                        OfficialCache::Damaged(error) => return Ok(Outcome::DamagedOfficialCache(error)),
                        OfficialCache::Missing => {}
                    }
                }
                let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
                let bundle = runtime.block_on(async {
                    tokio::select! { biased;
                        _ = &mut stopped => Ok(None),
                        result = SourceBundle::download() => result.map(Some),
                    }
                })?;
                let Some(bundle) = bundle else { return Ok(Outcome::Cancelled) };
                if stopped.try_recv() != Err(oneshot::error::TryRecvError::Empty) { return Ok(Outcome::Cancelled) }
                if let Some(store) = &store { store.cache_official(&bundle)? }
                Ok(Outcome::Bundle(bundle))
            })();
            let _ = send.send_blocking(result);
        });
        if let Err(error) = worker {
            self.status = Some(format!("Cannot start keymap import: {error}"));
            cx.notify();
            return;
        }
        self.network_cancel = Some(cancel);
        let task = cx.background_spawn(async move { receive.recv().await.context("Keymap import stopped")? });
        self.run(task, window, cx);
    }

    fn cancel_import(&mut self, cx: &mut Context<Self>) {
        self.network_cancel = None;
        self.revision = self.revision.wrapping_add(1);
        self.busy = false;
        self.status = Some("Import cancelled.".into());
        cx.notify();
    }

    fn choose(&mut self, input: OpenInput, window: &mut Window, cx: &mut Context<Self>) {
        let prompt = match input {
            OpenInput::Directory => "Choose local Zed keymap sources",
            OpenInput::Settings => "Choose Zed settings.json",
            OpenInput::Keymap => "Choose Zed keymap.json",
        };
        let directory = matches!(input, OpenInput::Directory);
        let limit = self.bundle.remaining() + self.bundle.user_keymap.as_ref().map_or(0, |text| text.len() as u64);
        let picker = cx.prompt_for_paths(PathPromptOptions { files: !directory, directories: directory, multiple: false,
            prompt: Some(prompt.into()) });
        let task = cx.background_spawn(async move {
            let result = picker.await.context("File selection stopped")?.map_err(|error| anyhow::anyhow!("{error}"))?;
            let Some(paths) = result else { return Ok(Outcome::Cancelled) };
            let Some(path) = paths.first() else { return Ok(Outcome::Cancelled) };
            Ok(match input {
                OpenInput::Directory => Outcome::Bundle(SourceBundle::read_local(path)?),
                OpenInput::Settings => Outcome::Settings(read_keyboard_settings(path)?),
                OpenInput::Keymap => Outcome::UserKeymap(read_user_keymap(path, limit)?),
            })
        });
        self.run(task, window, cx);
    }

    fn unsupported(&self) -> usize {
        self.prepared.as_ref().map_or(0, |prepared| prepared.outcomes().iter()
            .filter(|row| matches!(row.outcome, BindingDisposition::Unsupported(_))).count())
    }

    fn custom_modal_profile(&self) -> bool {
        self.choice.base == ZedBase::None && (self.choice.vim || self.choice.helix)
    }

    fn is_partial(&self) -> bool {
        self.custom_modal_profile() || self.inventory.is_incomplete() || self.unsupported() != 0
    }

    fn can_apply(&self) -> bool {
        !self.busy && self.loaded && self.store.is_some() && self.prepared.is_some()
            && self.inventory.blocking_source().is_none()
            && (self.partial || !self.is_partial())
    }

    fn apply_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_apply() { return }
        let mode = EditorModeProfile::from_choice(&self.choice);
        let partial = self.is_partial();
        let Some(prepared) = self.prepared.take() else { return };
        let bundle = self.bundle.clone();
        let choice = self.choice;
        let clipboard = bundle.editor_clipboard();
        let commands = command_digest(&prepared);
        let store = self.store.clone().expect("writable keymap store");
        let current = self.observed.clone();
        let result = cx.background_spawn(async move {
            let profile = SavedProfile::new(choice, bundle, partial, commands)?;
            let state = current.as_deref().cloned().unwrap_or_default().activate(Some(profile));
            let write = store.prepare(current.as_deref(), &state)?;
            Ok((write, state))
        });
        self.commit(result, prepared, mode, clipboard, window, cx);
    }

    fn restore(&mut self, previous: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy || !self.loaded { return }
        let Some(store) = self.store.clone() else { return };
        let current = self.observed.clone();
        let target = if previous { current.as_ref().and_then(|profiles| profiles.previous.clone()) } else { None };
        let prepare = || -> Result<(PreparedBindings, EditorModeProfile)> {
            let Some(profile) = &target else { return Ok((install::prepare_default(cx)?, EditorModeProfile::Default)) };
            ensure!(profile.choice.os == TargetOs::host(), "The previous profile belongs to a different platform");
            let mode = EditorModeProfile::from_choice(&profile.choice);
            let inventory = Inventory::build(&profile.bundle, profile.choice);
            let prepared = install::prepare(&inventory.candidates(), profile.choice.include_revers_defaults, cx)?;
            ensure!(command_digest(&prepared) == profile.commands, "The previous profile needs a new review");
            Ok((prepared, mode))
        };
        let (prepared, mode) = match prepare() {
            Ok(prepared) => prepared,
            Err(error) => { self.status = Some(format!("{error:#}")); cx.notify(); return; }
        };
        let clipboard = target.as_ref().map_or(ClipboardPolicy::Always, |profile| profile.bundle.editor_clipboard());
        let result = cx.background_spawn(async move {
            let state = current.as_deref().cloned().unwrap_or_default().activate(target);
            let write = store.prepare(current.as_deref(), &state)?;
            Ok((write, state))
        });
        self.commit(result, prepared, mode, clipboard, window, cx);
    }

    fn commit(&mut self, result: Task<Result<(PreparedWrite, SavedProfiles)>>, mut prepared: PreparedBindings,
        mode: EditorModeProfile, clipboard: ClipboardPolicy,
        window: &mut Window, cx: &mut Context<Self>,
    ) {
        self.busy = true;
        self.status = None;
        cx.spawn_in(window, async move |this, cx| {
            let result = result.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = false;
                match result.and_then(|(write, state)| {
                    let applied = install::apply(&mut prepared, window, cx, move || write.commit())?;
                    Ok((applied, state))
                }) {
                    Ok((ApplyState::Applied, state)) => {
                        activate_editor_profile(mode, clipboard, cx);
                        crate::keymaps::report_active(state.active.as_ref(), cx);
                        this.adopt_active(Some(&state));
                        this.observed = Some(Arc::new(state));
                        this.rebuild(window, cx);
                        this.status = Some("Keyboard profile applied.".into());
                    }
                    Ok((ApplyState::WaitingForPendingInput, _)) => {
                        this.status = Some("Finish the active key sequence in every window, then apply again.".into());
                    }
                    Err(error) => this.status = Some(format!("{error:#}")),
                }
                if this.prepared.is_none() && !this.busy && this.choice.os == TargetOs::host() {
                    if let Err(error) = this.prepare_inventory(cx) { this.status = Some(format!("{error:#}")) }
                }
                cx.notify();
            });
        }).detach();
        cx.notify();
    }

    fn prepare_inventory(&mut self, cx: &App) -> Result<()> {
        self.outcome_index.clear();
        self.prepared = None;
        if self.choice.os == TargetOs::host() {
            let prepared = install::prepare(&self.inventory.candidates(), self.choice.include_revers_defaults, cx)?;
            self.outcome_index.extend(prepared.outcomes().iter().enumerate().map(|(index, outcome)| {
                let origin = &outcome.origin;
                ((origin.source, origin.section, origin.order), index)
            }));
            self.prepared = Some(prepared);
        }
        Ok(())
    }

    fn outcome(&self, row: &InventoryRow) -> Option<&BindingOutcome> {
        let origin = &row.origin;
        let index = self.outcome_index.get(&(origin.source, origin.section, origin.order))?;
        self.prepared.as_ref()?.outcomes().get(*index)
    }

    fn filter(&mut self, cx: &mut Context<Self>) {
        let query = self.search.read(cx).value().trim().to_lowercase();
        let mut matched_context = BTreeMap::new();
        self.visible = self.inventory.rows.iter().enumerate().filter_map(|(index, row)| {
            if self.source.is_some_and(|source| source != row.origin.source) { return None }
            if self.disposition_filter.is_some_and(|filter| self.binding_filter(row) != filter) { return None }
            if query.is_empty() || row.keys.to_lowercase().contains(&query)
                || row.context.as_ref().is_some_and(|context| *matched_context
                    .entry((row.origin.source, row.origin.section)).or_insert_with(|| context.to_lowercase().contains(&query)))
                || row.origin.source.path().to_lowercase().contains(&query)
                || render::action_name(row).to_lowercase().contains(&query)
                || self.outcome(row).is_some_and(|outcome| [outcome.canonical, outcome.alternate_target]
                    .into_iter().flatten().any(|name| name.to_lowercase().contains(&query)))
                || self.binding_filter(row).label().to_lowercase().contains(&query)
            {
                Some(index)
            } else { None }
        }).collect();
        if self.inspected.is_some_and(|row| !self.visible.contains(&row)) { self.inspected = None }
        cx.notify();
    }

    fn binding_filter(&self, row: &InventoryRow) -> BindingFilter {
        match &row.disposition {
            RowDisposition::Invalid(_) => BindingFilter::Unavailable,
            RowDisposition::Inactive(_) => BindingFilter::Inactive,
            RowDisposition::Ready => match self.outcome(row).map(|row| &row.outcome) {
                Some(BindingDisposition::Bound { .. }) => BindingFilter::Available,
                Some(BindingDisposition::Null | BindingDisposition::Unbind) => BindingFilter::Overrides,
                Some(BindingDisposition::Unsupported(_)) => BindingFilter::Unavailable,
                None => BindingFilter::Preview,
            },
        }
    }
}
