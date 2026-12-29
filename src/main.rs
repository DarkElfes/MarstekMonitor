//! Marstek Monitor: a window onto a Marstek Venus battery on the local network.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod format;
mod log;
mod theme;

use std::borrow::Cow;

use gpui_kit::component::TitleBar;
use gpui_kit::{
    AppContext as _, AssetSource, Bounds, Result, SharedString, TaskExt as _, TitlebarOptions, WindowBounds,
    WindowOptions, assets, px, size,
};
use marstek_monitor::settings::{Settings, data_dir};

assets::icon_assets!(CardIcons, [Activity, CalendarClock, ChartColumn, Plug, SunMedium, Thermometer, UtilityPole, Zap]);

/// The icons the components need plus the ones of the cards.
struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        match CardIcons.load(path)? {
            Some(icon) => Ok(Some(icon)),
            None => assets::Assets.load(path),
        }
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        Ok([CardIcons.list(path)?, assets::Assets.list(path)?].concat())
    }
}

fn main() {
    gpui_kit::application().with_assets(Assets).run(|cx| {
        gpui_kit::init(cx);
        theme::apply(cx);

        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(1120.), px(800.)), cx))),
            window_min_size: Some(size(px(400.), px(500.))),
            titlebar: Some(TitlebarOptions { title: Some(app::TITLE.into()), ..TitleBar::title_bar_options() }),
            ..TitleBar::window_options()
        };
        gpui_kit::open_window(options, cx, |window, cx| {
            let dir = data_dir();
            let mut settings = Settings::load(&dir.join("settings.json"));
            settings.demo |= std::env::args().any(|arg| arg == "--demo");
            cx.on_window_closed(|cx, _| cx.quit()).detach();
            cx.new(|cx| app::MonitorApp::new(settings, dir, window, cx))
        })
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}
