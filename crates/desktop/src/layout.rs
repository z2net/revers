use std::{cell::Cell, collections::HashMap, rc::Rc};

use gpui_kit::component::dock::{
    BasePanel, DockArea, DockAreaRenderer, DockContext, DockLayout, DockPlacement, DockSkin, PaneRef, Panel,
    PanelEvent, PanelId, TabGroupContext, TabGroupRenderer, panel_handle,
};
use gpui_kit::component::dock::DockPlacement::{Bottom, Center, Left, Right};
use gpui_kit::*;

const MIN_CENTER_WIDTH: Pixels = px(360.);

struct WorkspaceSkin(Rc<DockSkin>);

impl DockAreaRenderer for WorkspaceSkin {
    fn closed_dock_extent(&self, placement: DockPlacement) -> Pixels {
        self.0.closed_dock_extent(placement)
    }

    fn render_dock(&self, dock: &DockContext, child: AnyElement, window: &mut Window, cx: &mut App) -> AnyElement {
        self.0.render_dock(dock, child, window, cx)
    }

    fn tab_group_renderer(&self) -> Rc<dyn TabGroupRenderer> {
        Rc::new(WorkspaceTabs(self.0.tab_group_renderer()))
    }
}

struct WorkspaceTabs(Rc<dyn TabGroupRenderer>);

impl TabGroupRenderer for WorkspaceTabs {
    fn render_tab_bar(&self, group: &TabGroupContext, window: &mut Window, cx: &mut App) -> AnyElement {
        let panel = group.active_panel().map(|panel| panel.panel_name(cx));
        if matches!(panel, Some("Files" | "Source" | "Analysis" | "Agent" | "Threads" | "Workspace Pages")) {
            Empty.into_any_element()
        } else {
            self.0.render_tab_bar(group, window, cx)
        }
    }
}

struct Pane {
    name: &'static str,
    view: AnyView,
    focus: FocusHandle,
}

impl EventEmitter<PanelEvent> for Pane {}

impl Focusable for Pane {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl BasePanel for Pane {
    fn panel_name(&self) -> &'static str {
        self.name
    }

    fn closable(&self, _: &App) -> bool {
        false
    }

    fn zoomable(&self, _: &App) -> bool {
        false
    }
}

impl Panel for Pane {
    fn title(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.name
    }
}

impl Render for Pane {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let context = match self.name {
            "Source" => "SourcePane",
            "Files" => "ProjectFiles",
            "Git Changes" => "GitPanel",
            "Analysis" => "AnalysisPanel",
            "Navigate" => "NavigatePanel",
            "Changes" => "ChangesPanel",
            "Agent" => "AgentPanel",
            "Debug" => "DebugPanel",
            "Run" => "Run",
            _ => "",
        };
        div().size_full().track_focus(&self.focus).key_context(context).child(self.view.clone())
    }
}

pub type Panels = Vec<(&'static str, AnyView)>;

pub struct Layout {
    pub area: Entity<DockArea>,
    panels: HashMap<&'static str, (PanelId, DockPlacement)>,
    folded: Cell<Option<DockPlacement>>,
}

impl Layout {
    pub fn new(id: &'static str, groups: [(DockPlacement, Panels); 4], window: &mut Window, cx: &mut App) -> Self {
        let mut kit_skin = None;
        let area = cx.new(|cx| {
            let skin = DockSkin::new(cx);
            kit_skin = Some(skin.clone());
            DockArea::new(id, Some(1), window, cx).with_renderer(Rc::new(WorkspaceSkin(skin)))
        });
        if let Some(skin) = kit_skin {
            skin.set_collapsed_tab_bar_visible(false, cx);
            skin.set_toggle_button_visible(false, cx);
        }
        let mut ids = HashMap::new();
        for (placement, panels) in groups {
            let mut tabs = DockLayout::tabs();
            for (name, view) in panels {
                let pane = cx.new(|cx| Pane { name, view, focus: cx.focus_handle() });
                let handle = panel_handle(pane);
                ids.insert(name, (handle.panel_id(cx), placement));
                tabs = tabs.panel_view(handle, cx);
            }
            area.update(cx, |area, cx| {
                area.set_dock(placement, tabs, window, cx);
                if placement != Center {
                    area.set_dock_collapsible(placement, true, window, cx);
                }
                match placement {
                    Left => area.set_dock_size(Left, px(240.), window, cx),
                    Right => area.set_dock_size(Right, px(300.), window, cx),
                    Bottom if area.is_dock_open(Bottom) => area.toggle_dock(Bottom, window, cx),
                    _ => {}
                }
            });
        }
        Self { area, panels: ids, folded: Cell::new(None) }
    }

    pub fn show(&self, name: &'static str, window: &mut Window, cx: &mut App) {
        self.select(name, true, window, cx);
    }

    pub fn select(&self, name: &'static str, focus: bool, window: &mut Window, cx: &mut App) {
        let Some(&(panel, _)) = self.panels.get(name) else { return };
        self.area.update(cx, |area, cx| {
            let placement = [Left, Right, Bottom].into_iter()
                .find(|placement| area.layout(*placement).is_some_and(|tree| tree.find_panel_node(panel).is_some()));
            if let Some(placement) = placement.filter(|placement| !area.is_dock_open(*placement)) {
                self.open_dock(area, placement, window, cx);
            }
            area.select_panel(panel, window, cx);
            if focus && let Some(view) = area.panel(panel) {
                view.focus_handle(cx).focus(window, cx);
            }
        });
    }

    pub fn show_wide(&self, name: &'static str, window: &mut Window, cx: &mut App) {
        if let Some(&(panel, Right)) = self.panels.get(name) {
            self.area.update(cx, |area, cx| {
                let placement = if Self::sides_fit(area, window) { Right } else { Center };
                Self::move_to(area, panel, placement, window, cx);
            });
        }
        self.show(name, window, cx);
    }

    pub fn visible(&self, name: &'static str, cx: &App) -> bool {
        let Some(&(panel, _)) = self.panels.get(name) else { return false };
        let area = self.area.read(cx);
        [Center, Left, Right, Bottom].into_iter().any(|placement| {
            (placement == Center || area.is_dock_open(placement)) && Self::active(area, placement, panel)
        })
    }

    pub(crate) fn panel_focused(&self, name: &'static str, window: &Window, cx: &App) -> bool {
        self.panels.get(name).and_then(|(panel, _)| self.area.read(cx).panel(*panel))
            .is_some_and(|view| view.focus_handle(cx).contains_focused(window, cx))
    }

    pub(crate) fn active_center(&self, cx: &App) -> Option<&'static str> {
        let area = self.area.read(cx);
        self.panels.iter().find_map(|(&name, &(panel, _))| Self::active(area, Center, panel).then_some(name))
    }

    pub(crate) fn has_in_center(&self, name: &'static str, cx: &App) -> bool {
        self.panels.get(name).is_some_and(|(panel, _)| {
            self.area.read(cx).layout(Center).is_some_and(|tree| tree.find_panel_node(*panel).is_some())
        })
    }

    pub fn toggle(&self, placement: DockPlacement, window: &mut Window, cx: &mut App) {
        self.area.update(cx, |area, cx| {
            if area.is_dock_open(placement) {
                area.toggle_dock(placement, window, cx);
            } else {
                self.open_dock(area, placement, window, cx);
            }
        });
    }

    pub fn fit(&self, window: &mut Window, cx: &mut App) {
        self.area.update(cx, |area, cx| {
            let documents = ["Source", "Analysis"].into_iter().filter_map(|name| match self.panels.get(name) {
                Some(&(panel, Right)) => Some(panel),
                _ => None,
            });
            if !Self::sides_fit(area, window) {
                if area.is_dock_open(Left) && area.is_dock_open(Right) {
                    let showing_page = self.panels.get("Workspace Pages")
                        .is_some_and(|(panel, _)| Self::active(area, Center, *panel));
                    if !showing_page && let Some(panel) = documents.filter(|panel| Self::active(area, Right, *panel)).next() {
                        Self::move_to(area, panel, Center, window, cx);
                    }
                    self.folded.set(Some(Right));
                    area.toggle_dock(Right, window, cx);
                }
            } else {
                let focused_center = documents.clone().find(|panel| Self::active(area, Center, *panel));
                for panel in documents.filter(|panel| Some(*panel) != focused_center).chain(focused_center) {
                    Self::move_to(area, panel, Right, window, cx);
                }
                if focused_center.is_some() && let Some(&(agent, _)) = self.panels.get("Agent") {
                    area.select_panel(agent, window, cx);
                }
                if let Some(folded) = self.folded.take().filter(|dock| !area.is_dock_open(*dock)) {
                    area.toggle_dock(folded, window, cx);
                }
                if focused_center.is_some() && !area.is_dock_open(Right) {
                    area.toggle_dock(Right, window, cx);
                }
            }
        });
    }

    fn active(area: &DockArea, placement: DockPlacement, panel: PanelId) -> bool {
        let Some(tree) = area.layout(placement) else { return false };
        let Some(node) = tree.find_panel_node(panel).and_then(|id| tree.find_node(id)) else { return false };
        matches!(node.kind(), PaneRef::Tabs { panels, active_ix } if panels.get(active_ix) == Some(&panel))
    }

    fn move_to(area: &mut DockArea, panel: PanelId, placement: DockPlacement, window: &mut Window, cx: &mut Context<DockArea>) {
        if area.layout(placement).is_some_and(|tree| tree.find_panel_node(panel).is_some()) {
            return;
        }
        if let Some(view) = area.panel(panel).cloned() {
            area.add_panel_view(view, placement, None, window, cx);
        }
    }

    fn open_dock(&self, area: &mut DockArea, placement: DockPlacement, window: &mut Window, cx: &mut Context<DockArea>) {
        let other = match placement {
            Left => Some(Right),
            Right => Some(Left),
            _ => None,
        };
        if let Some(other) = other.filter(|other| area.is_dock_open(*other) && !Self::sides_fit(area, window)) {
            self.folded.set(Some(other));
            area.toggle_dock(other, window, cx);
        }
        area.toggle_dock(placement, window, cx);
    }

    fn sides_fit(area: &DockArea, window: &Window) -> bool {
        let sides = area.dock_size(Left).unwrap_or_default() + area.dock_size(Right).unwrap_or_default();
        window.viewport_size().width >= sides + MIN_CENTER_WIDTH
    }
}
