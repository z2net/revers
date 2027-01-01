mod render;
mod repository;
#[cfg(test)]
mod tests;

use std::io::Read;
use std::path::PathBuf;

use anyhow::{Context as _, ensure};
use gpui_kit::component::diff::{DiffSide, DiffState};
use gpui_kit::*;

use crate::{scoped_files::ScopedRoot, source::SourceFile};
use super::keymap_actions::MenuCommand;

use self::repository::{Change, ChangeKey, Group, Preview as LoadedPreview, Scan};

pub(super) const PANEL: &str = "Git Changes";

pub(super) enum GitAction {
    OpenSource { root: PathBuf, file: SourceFile, line: Option<u32> },
}

enum Row {
    Header(Group),
    Change(Change),
}

enum Status {
    Idle,
    Loading,
    NoRepository,
    Ready(Vec<Row>),
    Failed(String),
}

enum Preview {
    None,
    Loading,
    Detail { message: String, source: Option<PathBuf> },
    Text { state: Entity<DiffState>, source: Option<PathBuf> },
}

pub(super) struct GitPanel {
    root: PathBuf,
    focus: FocusHandle,
    scroll: UniformListScrollHandle,
    status: Status,
    selected: Option<ChangeKey>,
    preview: Preview,
    revision: u64,
    preview_revision: u64,
    refresh_task: Option<Task<()>>,
    preview_task: Option<Task<()>>,
}

impl EventEmitter<GitAction> for GitPanel {}

impl Focusable for GitPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl GitPanel {
    pub(super) fn new(root: PathBuf, cx: &mut Context<Self>) -> Self {
        Self {
            focus: cx.focus_handle(), scroll: UniformListScrollHandle::new(),
            root, status: Status::Idle, selected: None, preview: Preview::None,
            revision: 0, preview_revision: 0, refresh_task: None, preview_task: None,
        }
    }

    pub(super) fn set_root(&mut self, root: PathBuf, cx: &mut Context<Self>) {
        if self.root == root {
            return;
        }
        self.root = root;
        self.revision = self.revision.wrapping_add(1);
        self.refresh_task = None;
        self.preview_task = None;
        self.status = Status::Idle;
        self.selected = None;
        self.preview = Preview::None;
        cx.notify();
    }

    pub(super) fn ensure_loaded(&mut self, cx: &mut Context<Self>) {
        if matches!(self.status, Status::Idle) {
            self.refresh(cx);
        }
    }

    pub(super) fn refresh(&mut self, cx: &mut Context<Self>) {
        if matches!(self.status, Status::Loading) {
            return;
        }
        self.revision = self.revision.wrapping_add(1);
        let revision = self.revision;
        let root = self.root.clone();
        let selected = self.selected.take();
        self.preview = Preview::None;
        self.preview_task = None;
        self.status = Status::Loading;
        let task = cx.background_spawn(async move { repository::scan(&root) });
        self.refresh_task = Some(cx.spawn(async move |entity, cx| {
            let result = task.await;
            let _ = entity.update(cx, |this, cx| {
                if this.revision != revision {
                    return;
                }
                this.refresh_task = None;
                this.status = match result {
                    Ok(Scan::NoRepository) => Status::NoRepository,
                    Ok(Scan::Changes(changes)) => Status::Ready(group_rows(changes)),
                    Err(error) => Status::Failed(format!("{error:#}")),
                };
                if let Status::Ready(rows) = &this.status && let Some(key) = selected {
                    let change = rows.iter().find_map(|row| match row {
                        Row::Change(change) if change.key == key => Some(change.clone()),
                        _ => None,
                    });
                    if let Some(change) = change {
                        this.select(change, cx);
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn select(&mut self, change: Change, cx: &mut Context<Self>) {
        if self.selected.as_ref() == Some(&change.key) {
            return;
        }
        self.preview_revision = self.preview_revision.wrapping_add(1);
        let revision = self.revision;
        let preview_revision = self.preview_revision;
        let root = self.root.clone();
        self.selected = Some(change.key.clone());
        self.preview = Preview::Loading;
        let task = cx.background_spawn(async move { repository::preview(&root, &change) });
        self.preview_task = Some(cx.spawn(async move |entity, cx| {
            let result = task.await;
            let _ = entity.update(cx, |this, cx| {
                if this.revision != revision || this.preview_revision != preview_revision {
                    return;
                }
                this.preview_task = None;
                this.preview = match result {
                    Ok(LoadedPreview::Text { files, source }) => Preview::Text {
                        state: cx.new(|cx| DiffState::new(files, cx)), source,
                    },
                    Ok(LoadedPreview::Detail(message, source)) => Preview::Detail { message: message.into(), source },
                    Err(error) => Preview::Detail { message: format!("{error:#}"), source: None },
                };
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn move_selection(&mut self, command: MenuCommand, cx: &mut Context<Self>) {
        let Status::Ready(rows) = &self.status else { return };
        let entries = || rows.iter().enumerate().filter_map(|(index, row)| match row {
            Row::Change(change) => Some((index, change)),
            Row::Header(_) => None,
        });
        let selected = self.selected.as_ref().and_then(|key| {
            entries().find_map(|(index, change)| (&change.key == key).then_some(index))
        });
        let target = match command {
            MenuCommand::SelectFirst => entries().next(),
            MenuCommand::SelectLast => entries().next_back(),
            MenuCommand::SelectNext => entries().find(|&(index, _)| selected.is_none_or(|selected| index > selected)),
            MenuCommand::SelectPrevious => entries().rfind(|&(index, _)| selected.is_none_or(|selected| index < selected)),
            _ => return,
        };
        if let Some((index, change)) = target {
            self.select(change.clone(), cx);
            self.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
        }
    }

    fn source_available(&self) -> bool {
        self.selected.is_some() && matches!(&self.preview,
            Preview::Text { source: Some(_), .. } | Preview::Detail { source: Some(_), .. })
    }

    fn open_source(&mut self, line: Option<(DiffSide, usize)>, cx: &mut Context<Self>) {
        let Some(selected) = &self.selected else { return };
        let (source, expected) = match &self.preview {
            Preview::Text { state, source } => {
                let expected = match line {
                    Some((DiffSide::Original, _)) => return,
                    Some((DiffSide::Modified, line)) if selected.group != Group::Staged => {
                        state.read(cx).files().iter().flat_map(|file| file.source_lines())
                            .find(|(position, _)| position.side() == DiffSide::Modified && position.line() == line)
                            .and_then(|(_, text)| u32::try_from(line).ok().map(|line| (line, text.clone())))
                    }
                    _ => None,
                };
                (source.clone(), expected)
            }
            Preview::Detail { source, .. } => (source.clone(), None),
            _ => return,
        };
        let Some(path) = source else { return };
        let root = self.root.clone();
        let revision = self.revision;
        let preview_revision = self.preview_revision;
        let task = cx.background_spawn(async move {
            let workspace = root.canonicalize()?;
            let relative = path.strip_prefix(&workspace).context("The Git path is outside this workspace")?;
            let file = ScopedRoot::open(&workspace)?.open_file(relative)?;
            let mut bytes = Vec::new();
            file.take(repository::MAX_PREVIEW_BYTES as u64 + 1).read_to_end(&mut bytes)?;
            ensure!(bytes.len() <= repository::MAX_PREVIEW_BYTES, "The file exceeds the 16 MiB Git preview limit");
            let file = SourceFile::decode(path, bytes)?;
            let line = expected.and_then(|(line, expected)| {
                let text = file.text.lines().nth(line.checked_sub(1)? as usize)?;
                (text == expected.as_ref()).then_some(line)
            });
            Ok::<_, anyhow::Error>((root, file, line))
        });
        cx.spawn(async move |entity, cx| {
            let result = task.await;
            let _ = entity.update(cx, |this, cx| {
                if this.revision != revision || this.preview_revision != preview_revision {
                    return;
                }
                match result {
                    Ok((root, file, line)) => cx.emit(GitAction::OpenSource { root, file, line }),
                    Err(error) => {
                        this.preview = Preview::Detail {
                            message: format!("Cannot open the source in this workspace: {error}"), source: None,
                        };
                        cx.notify();
                    }
                }
            });
        }).detach();
    }
}

fn group_rows(changes: Vec<Change>) -> Vec<Row> {
    let mut group = None;
    let mut rows = Vec::with_capacity(changes.len() + 3);
    for change in changes {
        if group != Some(change.key.group) {
            rows.push(Row::Header(change.key.group));
            group = Some(change.key.group);
        }
        rows.push(Row::Change(change));
    }
    rows
}
