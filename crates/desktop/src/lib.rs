extern crate gpui_kit as gpui;

pub mod assets;
pub mod editor;
mod extensions;
mod keymaps;
pub mod layout;
mod scoped_files;
pub mod settings;
pub mod shell;
pub mod source;
mod theme;
pub mod workspace;
mod zed_jsonc;

use gpui_kit::App;

pub fn init(cx: &mut App) {
    gpui_kit::init(cx);
    shell::init(cx);
    theme::init(cx);
    workspace::keymap_actions::init(cx);
}
