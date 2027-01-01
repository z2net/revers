use std::{borrow::Cow, rc::Rc};

use boltz_terminal::{TerminalColors, TerminalSettings, TerminalTheme};
use gpui_kit::component::{Theme, ThemeConfig, ThemeMode};
use gpui_kit::{App, px, rgb, rgba, transparent_black};

pub(crate) const INACTIVE_TITLE: u32 = 0x1e1f30;

const FONTS: &[&[u8]] = &[
    include_bytes!("../assets/fonts/IBMPlexSans-Regular.ttf"),
    include_bytes!("../assets/fonts/IBMPlexSans-Italic.ttf"),
    include_bytes!("../assets/fonts/IBMPlexSans-Medium.ttf"),
    include_bytes!("../assets/fonts/IBMPlexSans-SemiBold.ttf"),
    include_bytes!("../assets/fonts/IBMPlexSans-Bold.ttf"),
    include_bytes!("../assets/fonts/MesloLGLNerdFontMono-Regular.ttf"),
    include_bytes!("../assets/fonts/MesloLGLNerdFontMono-Italic.ttf"),
    include_bytes!("../assets/fonts/MesloLGLNerdFontMono-Bold.ttf"),
    include_bytes!("../assets/fonts/MesloLGLNerdFontMono-BoldItalic.ttf"),
    include_bytes!("../assets/fonts/IntoneMonoNerdFont-Regular.ttf"),
    include_bytes!("../assets/fonts/IntoneMonoNerdFont-Italic.ttf"),
    include_bytes!("../assets/fonts/IntoneMonoNerdFont-Bold.ttf"),
    include_bytes!("../assets/fonts/IntoneMonoNerdFont-BoldItalic.ttf"),
];

pub(crate) fn init(cx: &mut App) {
    let text_system = cx.text_system();
    if let Err(error) = text_system.add_fonts(FONTS.iter().copied().map(Cow::Borrowed).collect()) {
        eprintln!("Revers could not register bundled fonts: {error:#}");
    }
    let families = text_system.all_font_names();
    let resolve = |candidates: &[&str]| {
        candidates.iter().find_map(|candidate| families.iter().find(|font| font == candidate).cloned())
    };

    match serde_json::from_str::<ThemeConfig>(include_str!("../assets/espresso.json")) {
        Ok(mut config) => {
            config.font_family = resolve(&["IBM Plex Sans"]).map(Into::into);
            config.mono_font_family = resolve(&["MesloLGL Nerd Font Mono", "MesloLGL NF Mono"]).map(Into::into);
            Theme::update(cx, |theme| theme.apply_config(&Rc::new(config)));
        }
        Err(error) => {
            eprintln!("Revers could not load its bundled theme: {error}");
            Theme::change(ThemeMode::Dark, None, cx);
        }
    }

    let mut terminal = TerminalSettings::get_global(cx).clone();
    terminal.font_size = px(15.5);
    if let Some(font) = resolve(&["IntoneMono Nerd Font", "IntoneMono NF"]) {
        terminal.font_family = font;
    }
    cx.set_global(terminal);
    cx.set_global(TerminalTheme::new(TerminalColors {
        background: transparent_black(),
        foreground: rgb(0xcad3f5).into(),
        bright_foreground: rgb(0xcad3f5).into(),
        dim_foreground: rgb(0x8087a2).into(),
        cursor: rgb(0xf4dbd6).into(),
        selection: rgba(0x939ab740).into(),
        search_match: rgba(0x8bd5ca4d).into(),
        link_hover: rgb(0x91d7e3).into(),
        ansi: [
            0x494d64, 0xed8796, 0xa6da95, 0xeed49f, 0x8aadf4, 0xf5bde6, 0x8bd5ca, 0xa5adcb,
            0x5b6078, 0xec7486, 0x8ccf7f, 0xe1c682, 0x78a1f6, 0xf2a9dd, 0x63cbc0, 0xb8c0e0,
        ].map(|value| rgb(value).into()),
        dim: [
            0x494d64, 0xed8796, 0xa6da95, 0xeed49f, 0x8aadf4, 0xf5bde6, 0x8bd5ca, 0xa5adcb,
        ].map(|value| rgb(value).into()),
    }));
}
