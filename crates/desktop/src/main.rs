#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

use anyhow::Context as _;
use gpui_kit::component::TitleBar;
use gpui_kit::*;
use revers::workspace::Workspace;

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args_os().skip(1);
    if let Some(mode) = args.next() {
        return match mode.to_str() {
            Some("--worker") if args.next().is_none() => {
                let job: revers_api::Job = serde_json::from_reader(std::io::stdin().lock())?;
                let result = job.run(&revers_api::Registry::standard()).map_err(|e| format!("{e:#}"));
                serde_json::to_writer(std::io::stdout().lock(), &result)?;
                Ok(())
            }
            Some("--mcp") => {
                let path = args.next().ok_or_else(|| anyhow::anyhow!("Usage: revers --mcp <path>"))?;
                anyhow::ensure!(args.next().is_none(), "Usage: revers --mcp <path>");
                revers_mcp::serve(std::path::Path::new(&path))
            }
            _ => anyhow::bail!("Usage: revers [--mcp <path> | --worker]"),
        };
    }
    let root = std::env::current_dir()?;
    let root = root.canonicalize().with_context(|| format!("Cannot resolve the startup folder {}", root.display()))?;
    let settings = revers::settings::load_startup();
    gpui_kit::application().with_assets(revers::assets::Assets).run(move |cx| {
        revers::init(cx);
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        }).detach();
        let options = WindowOptions {
            window_background: WindowBackgroundAppearance::Blurred,
            ..TitleBar::window_options()
        };
        gpui_kit::open_window(options, cx, move |window, cx| {
            window.set_window_title("revers");
            cx.new(|cx| Workspace::with_settings(root, settings, window, cx))
        }).detach_and_log_err(cx);
        cx.activate(true);
    });
    Ok(())
}
