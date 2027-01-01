use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use gpui_kit::component::WindowExt;
use gpui_kit::component::input::{EditorState, Position, RopeExt};
use gpui_kit::test::{TestQueryExt, TestWindowExt};
use gpui_kit::{Entity, Modifiers, TestAppContext, VisualTestContext};
use serde_json::{Value, json};

use crate::keymaps::{catalog::{ProfileChoice, ZedBase}, install, inventory::Inventory, source::SourceBundle};
use crate::workspace::tests::{click, frame, open};

use super::{documents, session::Config};

const HEADER: &str = "int sum_values(int value);\r\n";
const BROKEN: &str = "int broken(void) { return missing_value; }\r\n";
const MAIN: &str = concat!(
    "#include \"api.h\"\r\n",
    "int sum_values(int value) { return value + 1; }\r\n",
    "int sample(void) { /* 🎯 */ return sum_values(3); }\r\n",
    "int second(void) { return sum_values(4); }\r\n",
);

struct ReplyObservation {
    uri: String,
    method: &'static str,
    reply: Option<Value>,
}

thread_local! {
    static OBSERVED_REPLY: RefCell<Option<ReplyObservation>> = const { RefCell::new(None) };
}

pub(super) fn record_reply(method: &str, uri: &str, value: &Value) {
    OBSERVED_REPLY.with_borrow_mut(|record| {
        if let Some(ReplyObservation { uri: expected, method: wanted, reply }) = record.as_mut() {
            if expected == uri && *wanted == method {
                *reply = Some(value.clone());
                if method == "completion" {
                    println!("rust-analyzer completion response: {value}");
                }
            }
        }
    });
}

fn wait(visual: &mut VisualTestContext, message: &str, mut ready: impl FnMut(&mut VisualTestContext) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(12);
    loop {
        frame(visual);
        if ready(visual) {
            return;
        }
        assert!(Instant::now() < deadline, "Timed out waiting for {message}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn command(visual: &mut VisualTestContext, text: &str) {
    visual.simulate_keystrokes("secondary-shift-p");
    frame(visual);
    visual.simulate_input(text);
    visual.simulate_keystrokes("enter");
    frame(visual);
}

fn click_label(visual: &mut VisualTestContext, label: &str) {
    let point = visual.update(|window, _| window.find_by_label(label).bounds().center());
    visual.simulate_click(point, Modifiers::none());
    frame(visual);
}

fn focused_editor(visual: &mut VisualTestContext) -> Entity<EditorState> {
    visual.update(|window, cx| window.focused_input(cx).unwrap().as_editor().unwrap().clone())
}

fn caret(visual: &mut VisualTestContext, editor: &Entity<EditorState>, position: Position) {
    visual.update(|window, cx| editor.update(cx, |state, cx| {
        state.focus(window, cx);
        state.set_cursor_position(position, window, cx);
    }));
    frame(visual);
}

fn connect(
    visual: &mut VisualTestContext, cx: &mut TestAppContext, lang: &'static str,
    executable: &Path, root: &Path, answer: &str,
) {
    command(visual, "connect language server");
    click(visual, lang);
    cx.simulate_path_prompt_response(|_| Some(vec![executable.to_owned()]));
    frame(visual);
    cx.simulate_path_prompt_response(|_| Some(vec![root.to_owned()]));
    wait(visual, "trust prompt", |_| cx.pending_prompt().is_some());
    assert_eq!(cx.pending_prompt().unwrap().0, "Trust this language server and folder?");
    cx.simulate_prompt_answer(answer);
    frame(visual);
}

fn rename_preview(visual: &mut VisualTestContext, name: &str) {
    command(visual, "rename symbol");
    wait(visual, "rename field", |visual| visual.update(|window, _| {
        window.try_find_by_label("New symbol name").is_some()
    }));
    visual.simulate_keystrokes("secondary-a");
    visual.simulate_input(name);
    click(visual, "source-rename-preview");
    wait(visual, "rename preview", |visual| visual.update(|window, _| {
        window.elements().iter().any(|element| element.label().is_some_and(|label| label.contains(" · columns ")))
    }));
}

fn check_clangd_diagnostics(visual: &mut VisualTestContext, main: &Entity<EditorState>,
    editor: &Entity<EditorState>, uri: &str, cx: &mut TestAppContext,
) {
    wait(visual, "clangd diagnostic publication", |_| OBSERVED_REPLY.with_borrow(|record| {
        record.as_ref().and_then(|record| record.reply.as_ref()).and_then(|reply| reply.get("diagnostics"))
            .and_then(Value::as_array).is_some_and(|diagnostics| diagnostics.iter().any(|diagnostic| {
                diagnostic.get("message").and_then(Value::as_str).is_some_and(|message| message.contains("missing_value"))
            }))
    }));
    let position = Position::new(0, BROKEN.find("missing_value").unwrap() as u32);
    assert_eq!(&focused_editor(visual), main);
    let profile = Inventory::build(&SourceBundle {
        user_keymap: Some(r#"[
          {"context":"SourceBuffer", "bindings":{"f8":"diagnostics::Deploy"}},
          {"context":"LspResults", "bindings":{"f9":"menu::SelectFirst","f10":"menu::Confirm"}}
        ]"#.into()),
        ..SourceBundle::default()
    }, ProfileChoice { base: ZedBase::None, ..ProfileChoice::default() });
    visual.update(|window, cx| {
        let mut prepared = install::prepare(&profile.candidates(), true, cx).unwrap();
        assert!(prepared.outcomes().iter().all(|row| matches!(row.outcome, install::BindingDisposition::Bound { .. })));
        assert_eq!(install::apply(&mut prepared, window, cx, || Ok(())).unwrap(), install::ApplyState::Applied);
    });
    frame(visual);
    visual.simulate_keystrokes("f8");
    let mut row = None;
    wait(visual, "diagnostic row", |visual| {
        row = visual.update(|window, _| window.elements().into_iter().find_map(|element| {
            element.label().filter(|label| label.starts_with("Error") && label.ends_with("diagnostics.c:1"))
                .map(str::to_owned)
        }));
        row.is_some()
    });
    visual.simulate_keystrokes("f9 f10");
    wait(visual, "focused diagnostic Source at missing_value", |visual| visual.update(|window, cx| {
        window.focused_input(cx).and_then(|input| input.as_editor().cloned()).as_ref() == Some(editor)
            && editor.read(cx).cursor_position() == position
    }));

    OBSERVED_REPLY.with_borrow_mut(|record| *record = Some(ReplyObservation {
        uri: uri.into(), method: "diagnostics", reply: None,
    }));
    visual.simulate_keystrokes("shift-end");
    visual.simulate_input("1; }");
    frame(visual);
    assert_eq!(editor.read_with(cx, |state, _| state.text().to_string()), "int broken(void) { return 1; }\n");
    wait(visual, "clangd empty diagnostic publication after correction", |_| OBSERVED_REPLY.with_borrow(|record| {
        record.as_ref().and_then(|record| record.reply.as_ref()).and_then(|reply| reply.get("diagnostics"))
            .and_then(Value::as_array).is_some_and(Vec::is_empty)
    }));
    OBSERVED_REPLY.with_borrow_mut(|record| *record = None);
    command(visual, "language server diagnostics");
    wait(visual, "diagnostic list cleared", |visual| visual.update(|window, cx| {
        window.active_dialog(cx).is_none() && window.try_find("source-lsp-status").and_then(|status| {
            status.label().map(|message| message.contains("No diagnostics have been reported"))
        }) == Some(true)
    }));
}

#[gpui_kit::test]
#[ignore = "requires REVERS_TEST_CLANGD pointing to the installed LLVM clangd"]
fn own_clangd_connects_and_edits_only_source_buffers(cx: &mut TestAppContext) {
    let clangd = PathBuf::from(std::env::var_os("REVERS_TEST_CLANGD").unwrap());
    assert!(clangd.is_absolute());
    let clangd = clangd.canonicalize().unwrap();
    assert!(clangd.file_name().unwrap().eq_ignore_ascii_case("clangd.exe"));
    let project = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap();
    let fixture = tempfile::Builder::new().prefix("lsp-clangd # λ ").tempdir_in(project.join("target")).unwrap();
    let root = fixture.path().canonicalize().unwrap();
    Config::validate(&clangd, &root, "c").unwrap();
    let header = root.join("api.h");
    let diagnostics = root.join("diagnostics.c");
    let main = root.join("main.c");
    std::fs::write(&header, HEADER).unwrap();
    std::fs::write(&diagnostics, BROKEN).unwrap();
    std::fs::write(&main, MAIN).unwrap();
    let ordinary_path = |path| documents::path(&documents::uri(path).unwrap()).unwrap();
    let compile_commands = [(&main, "c"), (&diagnostics, "c"), (&header, "c-header")].into_iter().map(|(path, language)| {
        let path = ordinary_path(path);
        json!({"directory": ordinary_path(&root), "file": path, "arguments": ["clang", "-x", language, path]})
    }).collect::<Vec<_>>();
    std::fs::write(root.join("compile_commands.json"), serde_json::to_vec(&compile_commands).unwrap()).unwrap();
    let version = std::process::Command::new(&clangd).arg("--version").current_dir(&root).output().unwrap();
    assert!(version.status.success());
    println!("{}", String::from_utf8_lossy(&version.stdout).trim());
    let uri = documents::uri(&main).unwrap();
    let drive = "file:///".len();
    let mut uppercase = uri.clone();
    uppercase[drive..drive + 1].make_ascii_uppercase();
    assert!(uri.as_bytes()[drive].is_ascii_lowercase() && uri.contains("%23") && uri.contains("%CE%BB"));
    assert_eq!(documents::uri(&documents::path(&uppercase).unwrap()).unwrap(), uri);
    println!("file URI: {uri}");

    cx.background_executor.allow_parking();
    let (handle, _) = open(cx, root.clone());
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    frame(&mut visual);
    click(&mut visual, ("file", 0usize));
    wait(&mut visual, "header Source tab", |visual| visual.update(|window, cx| {
        window.focused_input(cx).and_then(|input| input.as_editor().cloned())
            .is_some_and(|editor| editor.read(cx).text() == "int sum_values(int value);\n")
    }));
    let header_editor = focused_editor(&mut visual);
    click(&mut visual, ("file", 2usize));
    wait(&mut visual, "diagnostic Source tab", |visual| visual.update(|window, cx| {
        window.focused_input(cx).and_then(|input| input.as_editor().cloned())
            .is_some_and(|editor| editor.read(cx).text().to_string().contains("missing_value"))
    }));
    let diagnostic_editor = focused_editor(&mut visual);
    let diagnostic_uri = documents::uri(&diagnostics).unwrap();
    OBSERVED_REPLY.with_borrow_mut(|record| *record = Some(ReplyObservation {
        uri: diagnostic_uri.clone(), method: "diagnostics", reply: None,
    }));
    click(&mut visual, ("file", 3usize));
    wait(&mut visual, "main Source tab", |visual| visual.update(|window, cx| {
        window.focused_input(cx).and_then(|input| input.as_editor().cloned())
            .is_some_and(|editor| editor.read(cx).text().to_string().contains("🎯"))
    }));
    let main_editor = focused_editor(&mut visual);
    assert!(header_editor.read_with(cx, |state, _| state.text() == "int sum_values(int value);\n"));
    assert!(main_editor.read_with(cx, |state, _| state.text().to_string().contains("🎯")));

    for choice in ["Cancel", "Trust and Start"] {
        connect(&mut visual, cx, "c", &clangd, &root, choice);
        if choice == "Cancel" {
            assert!(visual.update(|window, _| window.try_find("source-lsp-status").is_none()));
        }
    }
    wait(&mut visual, "language server connection", |visual| visual.update(|window, _| {
        window.try_find("source-lsp-status").and_then(|status| status.label().map(str::to_owned))
            .is_some_and(|label| label.starts_with("C language server ·"))
    }));

    check_clangd_diagnostics(&mut visual, &main_editor, &diagnostic_editor, &diagnostic_uri, cx);
    assert_eq!(std::fs::read_to_string(&diagnostics).unwrap(), BROKEN);
    click(&mut visual, ("file", 3usize));
    assert_eq!(focused_editor(&mut visual), main_editor);

    let call = main_editor.read_with(cx, |state, _| {
        let offset = state.text().to_string().find("sum_values(3)").unwrap();
        state.text().offset_to_position(offset)
    });
    caret(&mut visual, &main_editor, call);
    command(&mut visual, "go to definition");
    wait(&mut visual, "definition", |visual| visual.update(|window, cx| {
        main_editor.read(cx).cursor_position() == Position::new(1, 4)
            || window.active_dialog(cx).is_some()
    }));
    if visual.update(|window, cx| window.active_dialog(cx).is_some()) {
        let label = format!("{}:2", revers_views::display_path(&documents::path(&uri).unwrap()));
        click_label(&mut visual, &label);
    }
    wait(&mut visual, "definition caret", |visual| visual.update(|_, cx| {
        main_editor.read(cx).cursor_position() == Position::new(1, 4)
    }));

    caret(&mut visual, &main_editor, call);
    command(&mut visual, "show symbol hover");
    wait(&mut visual, "symbol hover", |visual| visual.update(|window, cx| window.active_dialog(cx).is_some()));
    visual.simulate_keystrokes("escape");
    frame(&mut visual);

    caret(&mut visual, &main_editor, call);
    rename_preview(&mut visual, "unused_name");
    assert!(visual.update(|window, _| window.try_find("apply-rename").is_some()));
    visual.simulate_keystrokes("escape");
    frame(&mut visual);
    assert_eq!(main_editor.read_with(cx, |state, _| state.text().to_string()), MAIN.replace("\r\n", "\n"));
    assert_eq!(header_editor.read_with(cx, |state, _| state.text().to_string()), HEADER.replace("\r\n", "\n"));

    click(&mut visual, ("file", 0usize));
    click(&mut visual, gpui_kit::SharedString::from(format!("close-source-tab-{}", header_editor.entity_id().as_u64())));
    click(&mut visual, ("file", 3usize));
    caret(&mut visual, &main_editor, call);
    rename_preview(&mut visual, "closed_target_name");
    assert!(visual.update(|window, _| {
        window.try_find("apply-rename").is_none()
            && window.elements().iter().any(|element| element.label().is_some_and(|label| label.contains("api.h:1")))
    }), "a rename including a closed header must show that target and withhold Apply");
    visual.simulate_keystrokes("escape");
    frame(&mut visual);
    assert_eq!(main_editor.read_with(cx, |state, _| state.text().to_string()), MAIN.replace("\r\n", "\n"));
    assert_eq!(std::fs::read_to_string(&header).unwrap(), HEADER);

    click(&mut visual, ("file", 0usize));
    wait(&mut visual, "reopened rename target", |visual| visual.update(|window, cx| {
        window.focused_input(cx).and_then(|input| input.as_editor().cloned())
            .is_some_and(|editor| editor.read(cx).text() == "int sum_values(int value);\n")
    }));
    let header_editor = focused_editor(&mut visual);
    click(&mut visual, ("file", 3usize));
    caret(&mut visual, &main_editor, call);
    OBSERVED_REPLY.with_borrow_mut(|record| *record = Some(ReplyObservation { uri, method: "rename", reply: None }));
    rename_preview(&mut visual, "increment_value");
    assert!(visual.update(|window, _| window.try_find("apply-rename").is_some()));
    let reply = OBSERVED_REPLY.with_borrow_mut(|record| record.take().unwrap().reply.unwrap());
    let preview = visual.update(|window, _| window.elements().into_iter()
        .filter_map(|element| element.label().filter(|label| label.contains(" · columns ")).map(str::to_owned))
        .collect::<Vec<_>>());
    println!("clangd rename response: {reply}");
    println!("rename preview: {preview:?}");
    let header_uri = documents::uri(&header).unwrap();
    let is_header = |uri: &str| documents::path(uri).ok().and_then(|path| documents::uri(&path).ok())
        .is_some_and(|uri| uri == header_uri);
    let offers_header = reply.get("changes").and_then(Value::as_object)
        .is_some_and(|changes| changes.keys().any(|uri| is_header(uri)))
        || reply.get("documentChanges").and_then(Value::as_array).is_some_and(|changes| changes.iter().any(|change| {
            change.pointer("/textDocument/uri").and_then(Value::as_str).is_some_and(is_header)
        }));
    assert!(offers_header, "clangd did not return cross-file rename for the header");
    assert!(preview.iter().any(|label| label.contains("api.h:1")), "Header is missing from preview");
    assert!(main_editor.read_with(cx, |state, _| state.text().to_string().contains("sum_values(3)")));
    click(&mut visual, "apply-rename");
    assert_eq!(main_editor.read_with(cx, |state, _| state.text().to_string()),
        MAIN.replace("\r\n", "\n").replace("sum_values", "increment_value"));
    assert_eq!(header_editor.read_with(cx, |state, _| state.text().to_string()),
        HEADER.replace("\r\n", "\n").replace("sum_values", "increment_value"));
    assert_eq!(std::fs::read_to_string(&main).unwrap(), MAIN);
    assert_eq!(std::fs::read_to_string(&header).unwrap(), HEADER);

    let next = tempfile::Builder::new().prefix("lsp-next-root-").tempdir_in(project.join("target")).unwrap();
    let next_path = next.path().canonicalize().unwrap();
    let next_name = next_path.file_name().unwrap().to_string_lossy();
    command(&mut visual, "open folder");
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|_| Some(vec![next_path.to_owned()]));
    wait(&mut visual, "root change and language server exit", |visual| visual.update(|window, _| {
        window.try_find("source-lsp-status").is_none()
            && window.find("project-root-row").label() == Some(next_name.as_ref())
    }));
    assert_eq!(main_editor.read_with(cx, |state, _| state.text().to_string()),
        MAIN.replace("\r\n", "\n").replace("sum_values", "increment_value"));
    assert_eq!(header_editor.read_with(cx, |state, _| state.text().to_string()),
        HEADER.replace("\r\n", "\n").replace("sum_values", "increment_value"));
    println!("Observed clangd diagnostic publication, navigation and clearing, rename cancellation, closed target refusal, buffer-only rename and root-change shutdown.");
}

#[gpui_kit::test]
#[ignore = "requires REVERS_TEST_RUST_ANALYZER pointing to a standalone rust-analyzer and isolated Cargo"]
fn own_rust_analyzer_reads_unsaved_source_buffers(cx: &mut TestAppContext) {
    let server = PathBuf::from(std::env::var_os("REVERS_TEST_RUST_ANALYZER").unwrap());
    assert!(server.is_absolute());
    let server = server.canonicalize().unwrap();
    assert!(server.file_name().unwrap().eq_ignore_ascii_case("rust-analyzer.exe"));
    let project = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap();
    let fixture = tempfile::Builder::new().prefix("lsp-rust ").tempdir_in(project.join("target")).unwrap();
    let root = fixture.path().canonicalize().unwrap();
    Config::validate(&server, &root, "rust").unwrap();
    let source = root.join("source.rs");
    let initial = concat!(
        "pub fn add_one(value: i32) -> i32 { value + 1 }\n",
        "pub fn demo() -> i32 { /* 🎯 */ add_one(3) }\n",
    );
    std::fs::write(&source, initial).unwrap();
    std::fs::write(root.join("Cargo.toml"), concat!(
        "[package]\nname = \"revers_lsp_acceptance\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
        "[lib]\npath = \"source.rs\"\n[workspace]\n",
    )).unwrap();
    let version = std::process::Command::new(&server).arg("--version").current_dir(&root).output().unwrap();
    assert!(version.status.success());
    println!("{}", String::from_utf8_lossy(&version.stdout).trim());

    cx.background_executor.allow_parking();
    let (handle, _) = open(cx, root.clone());
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    frame(&mut visual);
    click(&mut visual, ("file", 1usize));
    wait(&mut visual, "Rust Source tab", |visual| visual.update(|window, cx| {
        window.focused_input(cx).and_then(|input| input.as_editor().cloned())
            .is_some_and(|editor| editor.read(cx).text() == initial)
    }));
    let editor = focused_editor(&mut visual);
    connect(&mut visual, cx, "rust", &server, &root, "Trust and Start");
    wait(&mut visual, "Rust language server connection", |visual| visual.update(|window, _| {
        window.try_find("source-lsp-status").and_then(|status| status.label().map(str::to_owned))
            .is_some_and(|label| label.starts_with("Rust language server ·"))
    }));

    let position = |value: &str, within: usize| editor.read_with(cx, |state, _| {
        let offset = state.text().to_string().find(value).unwrap();
        state.text().offset_to_position(offset + within)
    });
    caret(&mut visual, &editor, position("add_one(3)", 0));
    command(&mut visual, "find references");
    wait(&mut visual, "Rust symbol references", |visual| visual.update(|window, _| {
        window.elements().iter().any(|element| element.label().is_some_and(|label| label.ends_with("source.rs:2")))
    }));
    visual.simulate_keystrokes("escape");
    frame(&mut visual);

    caret(&mut visual, &editor, position("add_one(3)", "add_one".len()));
    visual.simulate_keystrokes("backspace");
    frame(&mut visual);
    assert!(editor.read_with(cx, |state, _| state.text().to_string().contains("add_on(3)")));
    let uri = documents::uri(&source).unwrap();
    OBSERVED_REPLY.with_borrow_mut(|record| *record = Some(ReplyObservation { uri, method: "completion", reply: None }));
    command(&mut visual, "complete symbol");
    let mut item = None;
    wait(&mut visual, "Rust completion", |visual| {
        item = visual.update(|window, _| window.elements().into_iter()
            .find_map(|element| element.label().filter(|label| label.contains("add_one")).map(str::to_owned)));
        item.is_some()
    });
    click_label(&mut visual, &item.unwrap());
    assert!(editor.read_with(cx, |state, _| state.text() == initial));
    assert_eq!(std::fs::read_to_string(&source).unwrap(), initial);

    command(&mut visual, "stop language server");
    wait(&mut visual, "Rust language server exit", |visual| visual.update(|window, _| {
        window.try_find("source-lsp-status").is_none()
    }));
    println!("Observed trusted launch, references, completion against an unsaved Rust buffer and shutdown.");
}
