use anyhow::{Context as _, Result, bail};
use gpui_kit::component::label::Label;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use revers_api::{Address, PROJECTION_REPORT, Query, Space, Version, parse_number};
use uuid::Uuid;

use crate::{AnalysisPanel, action, hex::{HexTarget, is_hex}, pseudocode::CodePosition};

pub(super) fn format_address(address: Address) -> String {
    let space = match address.space {
        Space::File => "File".into(),
        Space::Virtual => "VA".into(),
        Space::Other(id) => format!("Space({id})"),
    };
    format!("{space}:{:#x}", address.offset)
}

fn parse_address(text: &str) -> Result<Address> {
    let (space, offset) = text.trim().split_once(':').context("Prefix the address with VA: or File:")?;
    let space = space.trim().to_ascii_lowercase();
    let space = match space.as_str() {
        "va" => Space::Virtual,
        "file" => Space::File,
        s if s.starts_with("space(") && s.ends_with(')') => Space::Other(s[6..s.len() - 1].parse()?),
        _ => bail!("Unknown address space"),
    };
    Ok(Address { space, offset: parse_number(offset)? })
}

pub(super) struct Navigation {
    history: Vec<HistoryEntry>,
    index: usize,
}

struct HistoryEntry {
    query: Query,
    code: Option<CodePosition>,
    byte: HexTarget,
    command_at: Option<Address>,
}

impl Navigation {
    pub fn new(address: Address, count: usize) -> Self {
        Self::with_kind(address, count, "overview")
    }

    pub fn with_kind(address: Address, count: usize, kind: &str) -> Self {
        let query = Query { kind: kind.into(), at: address, filter: String::new(), count, skip: 0 };
        Self { history: vec![HistoryEntry { query, code: None, byte: HexTarget::First(0), command_at: None }], index: 0 }
    }

    pub fn current(&self) -> &Query {
        &self.history[self.index].query
    }

    pub fn remember_code(&mut self, code: CodePosition) {
        self.history[self.index].code = Some(code);
    }

    pub(super) fn hex_target(&self) -> HexTarget {
        self.history[self.index].byte
    }

    pub(super) fn remember_hex(&mut self, target: HexTarget) {
        let entry = &mut self.history[self.index];
        entry.byte = target;
        if entry.command_at.is_some() && let HexTarget::At(at) = target {
            entry.command_at = Some(at);
        }
    }

    pub(super) fn hex_command_address(&self) -> Option<Address> {
        self.history[self.index].command_at
    }

    pub fn code_position(&self, version: Version, debug_generation: Option<Uuid>) -> Option<&CodePosition> {
        self.history[self.index].code.as_ref().filter(|position| {
            position.version == version && position.debug_generation == debug_generation
        })
    }

    pub fn push(&mut self, query: Query) -> bool {
        if self.current() == &query {
            return false;
        }
        self.push_entry(query, HexTarget::First(0), None);
        true
    }

    fn push_hex_command(&mut self, query: Query, at: Address) {
        let target = HexTarget::At(at);
        if self.current() == &query && self.hex_target() == target {
            self.history[self.index].command_at = Some(at);
        } else {
            self.push_entry(query, target, Some(at));
        }
    }

    fn push_entry(&mut self, query: Query, byte: HexTarget, command_at: Option<Address>) {
        self.history.truncate(self.index + 1);
        self.history.push(HistoryEntry { query, code: None, byte, command_at });
        self.index += 1;
    }

    pub(super) fn can_move(&self, forward: bool) -> bool {
        if forward { self.index + 1 < self.history.len() } else { self.index > 0 }
    }

    pub(super) fn step(&mut self, forward: bool) -> bool {
        if !self.can_move(forward) {
            return false;
        }
        self.index = if forward { self.index + 1 } else { self.index - 1 };
        true
    }
}

impl AnalysisPanel {
    pub(super) fn go(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.ready() {
            return;
        }
        match parse_address(self.address.read(cx).value().as_str()) {
            Ok(at) if is_hex(&self.query().kind) => {
                self.navigate_hex(Query { at, skip: 0, ..self.query().clone() }, HexTarget::At(at), window, cx);
            }
            Ok(at) if self.query().kind == PROJECTION_REPORT && matches!(at.space, Space::Other(_)) => {
                self.follow_projection_row(at, window, cx);
            }
            Ok(at) => self.follow(at, window, cx),
            Err(error) => self.fail(format!("{error:#}"), cx),
        }
    }

    pub(super) fn follow(&mut self, at: Address, window: &mut Window, cx: &mut Context<Self>) {
        let mut query = self.query().clone();
        let executable = self.document.as_ref().is_some_and(|document| document.is_executable(at));
        query.kind = if executable { "listing" } else { "hex" }.into();
        query.at = at;
        query.filter.clear();
        query.skip = 0;
        self.navigate(query, window, cx);
    }

    pub(super) fn navigate(&mut self, query: Query, window: &mut Window, cx: &mut Context<Self>) {
        if !self.ready() {
            return;
        }
        self.remember_code_position(cx);
        let query = if is_hex(&query.kind) && !is_hex(&self.query().kind) {
            Query { count: self.hex.page_size(window), ..query }
        } else {
            query
        };
        if self.navigation.push(query) {
            self.present_query(window, cx);
        }
    }

    pub(super) fn navigate_hex(&mut self, query: Query, target: HexTarget, window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.navigate_hex_to(query, target, None, window, cx);
    }

    pub(super) fn navigate_hex_to(&mut self, query: Query, target: HexTarget, command_at: Option<Address>,
        window: &mut Window, cx: &mut Context<Self>,
    ) {
        if !self.ready() {
            return;
        }
        self.remember_code_position(cx);
        let changed = self.query() != &query;
        if let Some(at) = command_at {
            self.navigation.push_hex_command(query, at);
        } else {
            self.navigation.push(query);
            self.navigation.remember_hex(target);
        }
        if changed || self.report.is_none() {
            self.present_query(window, cx);
        } else {
            if let Some(at) = command_at {
                self.address.update(cx, |input, cx| input.set_value(format_address(at), window, cx));
            }
            self.restore_hex_selection(window, cx);
        }
    }

    pub(super) fn move_history(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !self.ready() {
            return;
        }
        self.remember_code_position(cx);
        if self.navigation.step(forward) {
            self.present_query(window, cx);
        }
    }

    pub(super) fn present_query(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.cancel_hex_search();
        self.sync_hex_context();
        let text = format_address(self.navigation.hex_command_address().unwrap_or(self.query().at));
        let filter = self.query().filter.clone();
        let count = self.query().count.to_string();
        self.address.update(cx, |input, cx| input.set_value(text, window, cx));
        self.filter.update(cx, |input, cx| input.set_value(filter, window, cx));
        self.page_size.update(cx, |input, cx| input.set_value(count, window, cx));
        self.sync_annotation(window, cx);
        self.refresh(window, cx);
    }
}

pub struct AnalysisNavigator {
    analysis: Entity<AnalysisPanel>,
    observation: Option<Subscription>,
}

impl AnalysisNavigator {
    pub fn new(analysis: Entity<AnalysisPanel>) -> Self {
        Self { analysis, observation: None }
    }
}

impl Render for AnalysisNavigator {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.observation.is_none() {
            self.observation = Some(cx.observe(&self.analysis, |_, _, cx| cx.notify()));
        }
        let view = &self.analysis;
        let panel = view.read(cx);
        let enabled = panel.ready();
        v_flex().p_2().gap_2().size_full()
            .child(h_flex().gap_1().flex_wrap()
                .child(action(view, "history-back", "Back", enabled && panel.navigation.can_move(false),
                    |panel, window, cx| panel.move_history(false, window, cx)))
                .child(action(view, "history-forward", "Forward", enabled && panel.navigation.can_move(true),
                    |panel, window, cx| panel.move_history(true, window, cx))))
            .when_some(panel.edit_address().filter(|_| panel.path().is_some()), |this, at| {
                this.child(Label::new(format_address(at)))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn preserves_address_spaces_and_rejects_overflow() {
        let file = parse_address("File:0x10").unwrap();
        let va = parse_address("va:0x10").unwrap();
        assert_ne!(file, va);
        assert_eq!(parse_address(&format_address(Address { space: Space::Other(71), offset: u64::MAX })).unwrap(),
            Address { space: Space::Other(71), offset: u64::MAX });
        assert!(parse_address("VA:10000000000000000").is_err());
        assert!(parse_address("10").is_err());
    }

    #[::core::prelude::v1::test]
    fn restores_page_and_truncates_forward_history() {
        let mut navigation = Navigation::new(Address::file(16), 128);
        let mut query = navigation.current().clone();
        query.skip = 128;
        query.filter = "entry".into();
        assert!(navigation.push(query.clone()));
        assert!(!navigation.push(query.clone()));
        let mut jump = query.clone();
        jump.at = Address::va(16);
        assert!(navigation.push(jump.clone()));
        assert!(navigation.step(false));
        assert_eq!(navigation.current(), &query);
        assert!(navigation.step(true));
        assert_eq!(navigation.current(), &jump);
        assert!(navigation.step(false));
        jump.at = Address::va(17);
        assert!(navigation.push(jump));
        assert!(!navigation.step(true));
    }
}
