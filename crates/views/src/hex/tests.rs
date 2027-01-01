use std::{fs, path::PathBuf, time::{Duration, Instant}};

use gpui_kit::base::Root;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{AppContext, TestAppContext, px, size};
use revers_api::{Address, HEX_ROW_BYTES};

use crate::AnalysisPanel;
use super::locate;

#[gpui_kit::test]
#[ignore = "requires REVERS_ACCEPTANCE_EXE from cargo test -p revers --test worker"]
fn find_offset_edit_and_export_in_a_narrow_hex_panel(cx: &mut TestAppContext) {
    let executable = PathBuf::from(std::env::var_os("REVERS_ACCEPTANCE_EXE").unwrap());
    assert!(executable.is_absolute() && executable.is_file());
    cx.background_executor.allow_parking();
    let directory = tempfile::tempdir().unwrap();
    let image = directory.path().join("hex-commands.bin");
    let other = directory.path().join("other.bin");
    let original = {
        let mut bytes = vec![0x11; 1024];
        bytes[47..50].copy_from_slice(b"A!C");
        bytes[512..515].copy_from_slice(b"A?C");
        bytes[700..704].copy_from_slice("тё".as_bytes());
        bytes[880..884].copy_from_slice("тё".as_bytes());
        bytes
    };
    fs::write(&image, &original).unwrap();
    fs::write(&other, [0x33, 0x44]).unwrap();
    let image_path = image.canonicalize().unwrap();
    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.bind_keys(crate::keymap::hex_default_bindings());
        cx.set_reduce_motion(true);
    });
    let mut panel = None;
    let handle = cx.open_window(size(px(320.), px(620.)), |window, cx| {
        let view = cx.new(|cx| {
            let mut view = AnalysisPanel::new(window, cx);
            view.set_worker_executable_for_test(executable);
            view
        });
        panel = Some(view.clone());
        Root::new(view, window, cx)
    });
    let panel = panel.unwrap();
    cx.update_window(handle.into(), |_, window, _| window.activate_window()).unwrap();
    cx.run_until_parked();
    cx.update_window(handle.into(), |_, window, cx| panel.update(cx, |panel, cx| {
        assert!(window.is_window_active());
        panel.open_hex(image.clone(), None, window, cx);
    })).unwrap();
    let settle = |cx: &mut TestAppContext, label: &str, ready: &dyn Fn(&AnalysisPanel) -> bool| {
        let deadline = Instant::now() + Duration::from_secs(8);
        loop {
            cx.run_until_parked();
            let finished = cx.update_window(handle.into(), |_, window, cx| {
                window.render_frame(cx);
                let panel = panel.read(cx);
                assert!(panel.error.is_none(), "Hex error: {:?}", panel.error);
                ready(panel)
            }).unwrap();
            if finished {
                break;
            }
            assert!(Instant::now() < deadline, "Hex did not finish {label}");
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    let wait = |cx: &mut TestAppContext, at: Address| {
        settle(cx, &format!("selecting {at:?}"), &|panel| {
            panel.hex.selected == Some(at) && panel.request.is_none() && panel.document.is_some()
        });
    };
    let byte = |at, cx: &gpui_kit::App| {
        let (row, column) = locate(panel.read(cx).hex_grid().unwrap(), Address::file(at)).unwrap();
        ("hex-byte", row * HEX_ROW_BYTES + column)
    };
    wait(cx, Address::file(0));
    cx.update_window(handle.into(), |_, window, cx| {
        assert!(panel.read(cx).hex.focus.is_focused(window));
        window.press("ctrl-f", cx);
        let field = window.find("hex-find-input");
        assert!(field.visible() && field.bounds().right() <= window.viewport_size().width);
        window.input("41 ?? 43", cx);
        window.press("enter", cx);
    }).unwrap();
    wait(cx, Address::file(47));
    cx.update_window(handle.into(), |_, window, cx| {
        let view = panel.read(cx);
        assert!(view.hex_match_contains(Address::file(47)));
        assert!(view.hex_match_contains(Address::file(49)));
        assert!(!view.hex_match_contains(Address::file(50)));
        assert_eq!(locate(view.hex_grid().unwrap(), Address::file(47)).unwrap().1, 15);
        assert_eq!(locate(view.hex_grid().unwrap(), Address::file(48)).unwrap().1, 0);
        window.press("f3", cx);
    }).unwrap();
    wait(cx, Address::file(512));
    cx.update_window(handle.into(), |_, window, cx| window.press("shift-enter", cx)).unwrap();
    wait(cx, Address::file(47));

    cx.update_window(handle.into(), |_, window, cx| {
        window.click("hex-find-next", cx);
        assert_eq!(window.find("hex-find-next").disabled(), Some(true));
        window.click(byte(48, cx), cx);
        assert_eq!(panel.read(cx).hex.selected, Some(Address::file(48)));
        assert_ne!(window.find("hex-find-next").disabled(), Some(true));
    }).unwrap();
    wait(cx, Address::file(48));
    cx.update_window(handle.into(), |_, window, cx| {
        window.click("hex-find-next", cx);
        assert_eq!(window.find("hex-find-next").disabled(), Some(true));
        panel.update(cx, |panel, cx| panel.choose_hex_source("original", window, cx));
    }).unwrap();
    wait(cx, Address::file(48));
    cx.update_window(handle.into(), |_, window, cx| panel.update(cx, |panel, cx| {
        assert_eq!(panel.query().kind, "original");
        assert!(!panel.hex_match_contains(Address::file(47)));
        panel.choose_hex_source("hex", window, cx);
    })).unwrap();
    wait(cx, Address::file(48));

    cx.update_window(handle.into(), |_, window, cx| {
        window.click("hex-find-format-text", cx);
        assert_eq!(window.find("hex-find-input").label(), Some("Find UTF-8 text"));
        window.press("ctrl-a", cx);
        window.input("тё", cx);
    }).unwrap();
    cx.update_window(handle.into(), |_, window, cx| window.click("hex-find-previous", cx)).unwrap();
    wait(cx, Address::file(880));
    cx.update_window(handle.into(), |_, window, cx| window.click("hex-find-previous", cx)).unwrap();
    wait(cx, Address::file(700));
    cx.update_window(handle.into(), |_, window, cx| {
        window.click("hex-find-format-hex", cx);
        window.press("ctrl-a", cx);
        window.input("41 ?? 43", cx);
        window.press("enter", cx);
    }).unwrap();
    wait(cx, Address::file(47));

    cx.update_window(handle.into(), |_, window, cx| window.press("escape", cx)).unwrap();
    let go = |cx: &mut TestAppContext, value: &str| {
        cx.update_window(handle.into(), |_, window, cx| {
            window.press("ctrl-g", cx);
            window.press("ctrl-a", cx);
            window.input(value, cx);
            window.press("enter", cx);
        }).unwrap();
    };
    go(cx, "0x20");
    wait(cx, Address::file(32));
    let aligned_query = cx.update(|cx| panel.read(cx).query().clone());
    go(cx, "+1");
    wait(cx, Address::file(33));
    cx.update(|cx| {
        let view = panel.read(cx);
        let grid = view.hex_grid().unwrap();
        let (row, column) = locate(grid, Address::file(33)).unwrap();
        assert_eq!((grid.rows[row].at, column), (Address::file(32), 1));
        assert_eq!(view.query(), &aligned_query);
        assert_eq!(view.address.read(cx).value().as_str(), "File:0x21");
    });
    for (forward, at, address) in [(false, 32, "File:0x20"), (true, 33, "File:0x21")] {
        cx.update_window(handle.into(), |_, window, cx| panel.update(cx, |view, cx| {
            view.move_history(forward, window, cx);
        })).unwrap();
        wait(cx, Address::file(at));
        cx.update(|cx| assert_eq!(panel.read(cx).address.read(cx).value().as_str(), address));
    }
    for (value, at) in [("48", 48), ("47", 47), ("-1", 46), ("0x2F", 47), ("0x30", 48)] {
        go(cx, value);
        wait(cx, Address::file(at));
        cx.update(|cx| assert_eq!(panel.read(cx).hex.commands.mode, None));
    }
    go(cx, "1024");
    cx.update_window(handle.into(), |_, window, cx| {
        let view = panel.read(cx);
        assert_eq!(view.hex.selected, Some(Address::file(48)));
        assert_eq!(view.hex.commands.message.as_deref(), Some("File offset is outside the current image"));
        window.press("escape", cx);
    }).unwrap();
    wait(cx, Address::file(48));
    cx.update_window(handle.into(), |_, window, cx| {
        assert!(panel.read(cx).hex.focus.is_focused(window));
        window.press("f2", cx);
        assert!(!panel.read(cx).dirty());
        window.click(byte(49, cx), cx);
        window.click("hex-edit-input", cx);
        window.input("42 44", cx);
        window.press("enter", cx);
    }).unwrap();
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(panel.read(cx).hex.selected, Some(Address::file(49)));
        assert_eq!(window.find("hex-edit-input").value(), Some("42 44"));
        assert_ne!(window.find("hex-apply").disabled(), Some(true), "{:?}", panel.read(cx).hex.commands.message);
        window.click(byte(50, cx), cx);
        assert_eq!(window.find("hex-apply").disabled(), Some(true));
        window.press("escape", cx);
        assert!(panel.read(cx).dirty());
        window.press("f2", cx);
        assert_eq!(window.find("hex-apply").disabled(), Some(true));
        window.click(byte(49, cx), cx);
        window.click("hex-edit-input", cx);
        window.press("enter", cx);
    }).unwrap();
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        assert_ne!(window.find("hex-apply").disabled(), Some(true), "{:?}", panel.read(cx).hex.commands.message);
        window.click("hex-apply", cx);
    }).unwrap();
    wait(cx, Address::file(49));
    let bytes = |cx: &mut TestAppContext| cx.update(|cx| {
        panel.read(cx).document.as_ref().unwrap().working_bytes_for_patch(Address::file(49), 2).unwrap()
    });
    assert_eq!(bytes(cx), b"BD");
    cx.update_window(handle.into(), |_, window, cx| window.click("hex-undo", cx)).unwrap();
    wait(cx, Address::file(49));
    assert_eq!(bytes(cx), b"C\x11");
    cx.update_window(handle.into(), |_, window, cx| window.click("hex-redo", cx)).unwrap();
    wait(cx, Address::file(49));
    assert_eq!(bytes(cx), b"BD");
    cx.update_window(handle.into(), |_, window, cx| window.click("hex-export-working", cx)).unwrap();
    let copy = directory.path().join("copy.bin");
    cx.simulate_new_path_selection(|_| Some(copy.clone()));
    settle(cx, "publishing the working copy", &|view| view.export_task.is_none() && !view.export_writing);
    assert_eq!(&fs::read(copy).unwrap()[49..51], b"BD");

    cx.update_window(handle.into(), |_, window, cx| {
        window.click("hex-edit-input", cx);
        window.input("FF", cx);
    }).unwrap();
    cx.update_window(handle.into(), |_, window, cx| panel.update(cx, |panel, cx| {
        assert!(panel.hex_edit_dirty());
        panel.open_hex(other.clone(), None, window, cx);
    })).unwrap();
    settle(cx, "asking before replacement", &|view| view.pending_open.is_some());
    cx.update_window(handle.into(), |_, window, cx| {
        assert!(window.find("cancel-open").visible());
        assert_eq!(window.find("save-and-open").disabled(), Some(true));
        window.click("cancel-open", cx);
        window.render_frame(cx);
        let view = panel.read(cx);
        assert_eq!(view.path().as_deref(), Some(image_path.as_path()));
        assert!(view.pending_open.is_none() && view.hex_edit_dirty());
        assert_eq!(window.find("hex-edit-input").value(), Some("FF"));
    }).unwrap();
    assert_eq!(bytes(cx), b"BD");
    assert_eq!(fs::read(image).unwrap(), original);
}
