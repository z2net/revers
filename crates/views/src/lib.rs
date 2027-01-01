mod edits;
mod export;
mod hex;
pub mod keymap;
mod navigation;
mod open;
mod projection;
mod providers;
mod pseudocode;
mod raw_open;
mod reports;
mod symbols;
mod worker;

#[cfg(test)]
extern crate gpui_kit as gpui;

use std::path::{Path, PathBuf};

pub use edits::AnalysisEdits;
pub use navigation::AnalysisNavigator;
use gpui_kit::component::button::Button;
use gpui_kit::component::dialog::DialogId;
use gpui_kit::component::input::{EditorState, InputEvent, InputState};
use gpui_kit::component::VirtualListScrollHandle;
use gpui_kit::component::{Disableable, Sizable};
use gpui_kit::*;
use revers_api::{Address, Document, ProjectionRequest, Query, Report, SourceLocation, Version};

use edits::EditState;
use navigation::Navigation;
use open::OpenRequest;
use providers::PendingSelection;
use raw_open::RawOpen;

const REPORT_ROW_HEIGHT: f32 = 40.;

/// A presentation path for labels and menus. Filesystem operations use the original path.
pub fn display_path(path: &Path) -> String {
    let text = path.to_string_lossy();
    #[cfg(windows)]
    if let Some(std::path::Component::Prefix(prefix)) = path.components().next() {
        use std::path::Prefix;
        match prefix.kind() {
            Prefix::VerbatimDisk(_) => return text.strip_prefix(r"\\?\").unwrap_or(&text).to_owned(),
            Prefix::VerbatimUNC(..) => {
                if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
                    return format!(r"\\{rest}");
                }
            }
            _ => {}
        }
    }
    text.into_owned()
}

#[derive(Clone, Debug)]
pub enum AnalysisAction {
    Opened(PathBuf),
    Attach(String),
    OpenSource(SourceLocation),
}

pub struct AnalysisPanel {
    document: Option<Document>,
    navigation: Navigation,
    edits: EditState,
    address: Entity<InputState>,
    filter: Entity<InputState>,
    page_size: Entity<InputState>,
    initial_page_size: usize,
    raw: bool,
    raw_open: Entity<RawOpen>,
    code: Entity<EditorState>,
    detail: Entity<EditorState>,
    detail_row: Option<usize>,
    report_scroll: VirtualListScrollHandle,
    compact_header: bool,
    hex: hex::HexView,
    text_report: bool,
    report: Option<Report>,
    accepted_stamp: Option<revers_api::export::ExportStamp>,
    #[cfg(feature = "test-support")]
    test_worker_executable: Option<PathBuf>,
    export_task: Option<Task<()>>,
    export_writing: bool,
    request: Option<worker::Request>,
    generation: u64,
    opening: Option<Task<()>>,
    picker: Option<Task<()>>,
    pdb_task: Option<Task<()>>,
    pending_open: Option<OpenRequest>,
    raw_retry: Option<(OpenRequest, bool)>,
    image_selection: Option<PendingSelection>,
    projections: ProjectionRequest,
    projection_dialog: Option<DialogId>,
    writing: Option<(PathBuf, Task<()>)>,
    status: String,
    error: Option<String>,
}

impl EventEmitter<AnalysisAction> for AnalysisPanel {}

impl AnalysisPanel {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let address = cx.new(|cx| InputState::new(window, cx).placeholder("Go to VA:0x1000 or File:0x0"));
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Filter or search"));
        let visible_rows = (window.viewport_size().height / px(REPORT_ROW_HEIGHT)).floor() as usize;
        let initial_page_size = visible_rows.max(1);
        let page_size = cx.new(|cx| InputState::new(window, cx).default_value(initial_page_size.to_string()));
        let raw_open = cx.new(|cx| RawOpen::new(window, cx));
        let code = cx.new(|cx| EditorState::new(window, cx).line_number(true));
        cx.observe(&code, |this, _, cx| {
            if this.query().kind == "decompile" {
                cx.notify();
            }
        }).detach();
        let detail = cx.new(|cx| EditorState::new(window, cx));
        cx.subscribe_in(&address, window, |this, _, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.go(window, cx);
            }
        }).detach();
        cx.subscribe_in(&filter, window, |this, _, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.search(window, cx);
            }
        }).detach();
        cx.subscribe_in(&page_size, window, |this, _, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.set_page_size(window, cx);
            }
        }).detach();
        Self {
            document: None, navigation: Navigation::new(Address::file(0), initial_page_size),
            edits: EditState::new(window, cx), address, filter, page_size, initial_page_size,
            raw: false, raw_open, code, detail, detail_row: None,
            report_scroll: VirtualListScrollHandle::new(), compact_header: false, hex: hex::HexView::new(window, cx),
            text_report: false, report: None, request: None,
            accepted_stamp: None, export_task: None, export_writing: false,
            #[cfg(feature = "test-support")]
            test_worker_executable: None,
            generation: 0,
            opening: None, picker: None, pdb_task: None, pending_open: None, raw_retry: None, image_selection: None,
            projections: ProjectionRequest::default(),
            projection_dialog: None, writing: None, status: String::new(), error: None,
        }
    }

    #[cfg(feature = "test-support")]
    pub fn set_worker_executable_for_test(&mut self, executable: PathBuf) {
        self.test_worker_executable = Some(executable);
    }

    pub fn dirty(&self) -> bool {
        self.writing.is_some() || self.has_edit_drafts() || self.document.as_ref().is_some_and(Document::dirty)
    }

    fn has_edit_drafts(&self) -> bool {
        self.edits.drafts || self.hex_edit_dirty()
    }

    pub fn path(&self) -> Option<PathBuf> {
        self.document.as_ref().map(|document| document.path().to_path_buf())
            .or_else(|| self.writing.as_ref().map(|(path, _)| path.clone()))
    }

    pub fn saving(&self) -> bool {
        self.writing.is_some()
    }

    pub fn saving_or_exporting(&self) -> bool {
        self.saving() || self.export_writing
    }

    fn ready(&self) -> bool {
        self.document.is_some() && self.opening.is_none() && self.pending_open.is_none()
            && self.image_selection.is_none()
    }

    fn fail(&mut self, message: impl Into<String>, cx: &mut Context<Self>) {
        self.error = Some(message.into());
        cx.notify();
    }

    fn version(&self) -> Option<Version> {
        self.document.as_ref().map(Document::version)
    }

    fn query(&self) -> &Query {
        self.navigation.current()
    }
}

fn action(
    panel: &Entity<AnalysisPanel>, id: impl Into<ElementId>, title: impl Into<SharedString>, enabled: bool,
    run: impl Fn(&mut AnalysisPanel, &mut Window, &mut Context<AnalysisPanel>) + 'static,
) -> Button {
    let panel = panel.downgrade();
    Button::new(id).label(title).small().disabled(!enabled).on_click(move |_, window, cx| {
        let _ = panel.update(cx, |panel, cx| run(panel, window, cx));
    })
}
