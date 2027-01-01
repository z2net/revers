use std::path::PathBuf;

use gpui_kit::component::input::EditorState;
use gpui_kit::*;

use super::{Sources, editor_state};
use crate::source::{Save, SourceFile};

impl Sources {
    pub(crate) fn save(&mut self, save_as: bool, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(tab) = self.tabs.get(self.active) {
            self.save_tab(&tab.code.clone(), save_as, window, cx);
        }
    }

    pub(super) fn save_tab(
        &mut self, code: &Entity<EditorState>, save_as: bool, window: &mut Window, cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.tabs.iter().find(|tab| tab.code == *code && tab.saving.is_none() && !self.picking_save)
        else { return };
        let code = tab.code.clone();
        self.hex_path = None;
        if !save_as && let Some(base) = tab.base.clone() {
            self.write(code, base.path.clone(), Some(base), window, cx);
            return;
        }
        self.picking_save = true;
        let picker = cx.prompt_for_new_path(&self.root, None);
        cx.spawn_in(window, async move |this, cx| {
            let result = picker.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.picking_save = false;
                match result {
                    Ok(Ok(Some(path))) => this.write(code, path, None, window, cx),
                    Ok(Err(error)) => this.status = error.to_string(),
                    _ => {}
                }
                cx.notify();
            });
        }).detach();
        cx.notify();
    }

    pub(super) fn replace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(self.active) else { return };
        if let Some((disk, _)) = tab.conflict.clone() {
            self.write(tab.code.clone(), disk.path.clone(), Some(disk), window, cx);
        }
    }

    pub(super) fn use_disk(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let conflict = self.tabs.get(self.active).and_then(|tab| tab.conflict.as_ref()).map(|(disk, _)| &disk.path);
        if conflict.is_some_and(|path| self.tabs.iter().enumerate().any(|(index, tab)| {
            index != self.active && (tab.base.as_ref().is_some_and(|file| file.path == *path)
                || tab.saving.as_ref() == Some(path))
        })) {
            self.status = "This path is already open in another tab.".into();
            cx.notify();
            return;
        }
        let Some(tab) = self.tabs.get_mut(self.active).filter(|tab| tab.saving.is_none()) else { return };
        if let Some((disk, _)) = tab.conflict.take() {
            let language = self.languages.language_for(&disk.path);
            tab.code.update(cx, |state, cx| {
                state.set_highlighter(language, cx);
                state.set_value(disk.text.to_string(), window, cx);
            });
            tab.base = Some(disk);
            tab.dirty = false;
            let code = tab.code.clone();
            self.sync_language_document(&code, None, cx);
            self.status.clear();
            cx.notify();
        }
    }

    fn write(
        &mut self, code: Entity<EditorState>, path: PathBuf, base: Option<SourceFile>,
        window: &mut Window, cx: &mut Context<Self>,
    ) {
        let destination = if base.is_none() {
            match path.canonicalize() {
                Ok(path) => Ok(path),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => SourceFile::destination(&path),
                Err(error) => Err(error.into()),
            }
        } else {
            Ok(path)
        };
        let path = match destination {
            Ok(path) => path,
            Err(error) => {
                self.status = format!("{error:#}");
                cx.notify();
                return;
            }
        };
        if self.analysis_path.as_ref() == Some(&path) {
            self.status = "Cannot save source text over the analyzed file.".into();
            cx.notify();
            return;
        }
        if self.tabs.iter().any(|tab| tab.code != code && (
            tab.base.as_ref().is_some_and(|file| file.path == path) || tab.saving.as_ref() == Some(&path)
        )) {
            self.status = "This path is already open in another tab.".into();
            cx.notify();
            return;
        }
        let Some(tab) = self.tabs.iter_mut().find(|tab| tab.code == code && tab.saving.is_none()) else { return };
        tab.saving = Some(path.clone());
        let text = code.read(cx).value();
        let contents = text.clone();
        let save = cx.background_spawn(async move { SourceFile::save(&path, &contents, base.as_ref()) });
        cx.spawn_in(window, async move |this, cx| {
            let result = save.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let Some(tab) = this.tabs.iter_mut().find(|tab| tab.code == code) else { return };
                tab.saving = None;
                match result {
                    Ok(Save::Written(file)) => {
                        tab.dirty = text != code.read(cx).value();
                        let language = this.languages.language_for(&file.path);
                        code.update(cx, |state, cx| state.set_highlighter(language, cx));
                        this.status.clear();
                        let written = file.text.clone();
                        tab.base = Some(file);
                        tab.conflict = None;
                        this.sync_language_document(&code, Some(written), cx);
                    }
                    Ok(Save::Conflict(disk)) => {
                        let language = this.languages.language_for(&disk.path);
                        let comparison = cx.new(|cx| {
                            editor_state(this.preferences, language, disk.text.to_string(), window, cx)
                        });
                        tab.conflict = Some((disk, comparison));
                        this.status.clear();
                    }
                    Err(error) => this.status = format!("{error:#}"),
                }
                cx.notify();
            });
        }).detach();
        cx.notify();
    }
}
