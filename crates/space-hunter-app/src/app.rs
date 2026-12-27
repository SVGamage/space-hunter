//! Start-up: what happens before there is a window, and opening it.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use gpui::{
    App, AppContext, Bounds, Entity, Pixels, Size, TextSystem, Window, WindowBackgroundAppearance,
    WindowBounds, WindowOptions, font, px, size,
};
use gpui_component::{Root, TitleBar};
use space_hunter_core::cleanup::Environment;
use space_hunter_core::config::{config_dir, load_config};
use space_hunter_core::system::{appearance, is_elevated, restrict_dll_search, windows_build};
use space_hunter_core::update::tidy;

use crate::args;
use crate::session::{Session, System};
use crate::strings;
use crate::ui::Shell;
use crate::ui::icons::Icons;
use crate::ui::theme::{self, Look};

pub fn run() {
    // Before anything can load a DLL. If it fails, Windows' own order
    // applies; there is nobody to tell yet.
    let _ = restrict_dll_search();
    let look = load_look();
    let app = gpui_platform::application().with_assets(Icons);
    look_up_fonts(app.text_system());
    app.run(move |cx: &mut App| {
        gpui_component::init(cx);
        crate::ui::init(cx);
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        // Starting GPUI takes far longer than reading a small file.
        open_window(look.recv().unwrap_or_default(), cx);
        std::thread::spawn(tidy_up);
    });
}

/// Deletes the version that an update replaced. It may still be closing.
fn tidy_up() {
    if let Ok(exe) = std::env::current_exe() {
        tidy(&exe, is_elevated(), Duration::from_secs(30));
    }
}

/// Looks up fonts on another thread while GPUI sets up the graphics card.
///
/// `gpui_component::init` asks for a font that does not exist, to see what a
/// missing one looks like, and that makes Windows check its fonts for
/// changes several times over: 180 ms on the start-up path. The answer is
/// kept, so asking first makes `init` quick. If a new version asks for
/// another name, start-up only gets slower again.
fn look_up_fonts(text: Arc<TextSystem>) {
    std::thread::spawn(move || {
        let ours = theme::font_family(windows_build());
        for name in ["gpui-kit-font-that-is-not-installed", ours] {
            text.resolve_font(&font(name));
        }
    });
}

/// Reads what the first frame needs, while GPUI starts.
fn load_look() -> Receiver<Look> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        // Only the theme is used, so no paths need to be known.
        let setting = config_dir()
            .map(|dir| load_config(&dir, &Environment::default()).theme)
            .unwrap_or_default();
        let _ = tx.send(Look {
            setting,
            windows: appearance(),
            build: windows_build(),
        });
    });
    rx
}

/// How large the window is at first. On a small or much enlarged screen it
/// takes what there is, without the taskbar.
fn first_size(screen: Option<Size<Pixels>>) -> Size<Pixels> {
    let wanted = size(px(1360.), px(860.));
    screen.map_or(wanted, |screen| wanted.min(&screen))
}

fn open_window(look: Look, cx: &mut App) {
    let screen = cx.primary_display().map(|d| d.visible_bounds().size);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            first_size(screen),
            cx,
        ))),
        window_min_size: Some(size(px(720.), px(480.))),
        // Windows before 11 22H2 does nothing about it, and `Shell` paints
        // over it where it can't be read on.
        window_background: WindowBackgroundAppearance::MicaBackdrop,
        ..TitleBar::window_options()
    };
    cx.open_window(options, move |window, cx| {
        let scan = args::parse(std::env::args_os().skip(1)).scan;
        root(look, System::real(), scan, window, cx)
    })
    .detach();
}

/// Builds the window's contents.
fn root(
    look: Look,
    system: System,
    scan: Option<String>,
    window: &mut Window,
    cx: &mut App,
) -> Entity<Root> {
    window.set_window_title(strings::APP_NAME);
    theme::apply(look, window.appearance(), cx);
    window
        .observe_window_appearance(|window, cx| {
            let look = Look {
                windows: appearance(),
                ..theme::current(cx)
            };
            theme::apply(look, window.appearance(), cx);
        })
        .detach();
    #[cfg(debug_assertions)]
    exit_after_start(window);
    let session = cx.new(|cx| Session::new(system, scan, cx));
    let shell = cx.new(|cx| Shell::new(session, window, cx));
    cx.new(|cx| Root::new(shell, window, cx))
}

/// For `tests/dll.rs`: with `--exit-after-start`, prints the loaded DLLs
/// after a few frames and quits.
#[cfg(debug_assertions)]
fn exit_after_start(window: &mut Window) {
    fn after(frames: u32, window: &mut Window) {
        window.on_next_frame(move |window, cx| {
            if frames > 0 {
                after(frames - 1, window);
                window.refresh();
                return;
            }
            for m in space_hunter_core::system::loaded_modules().unwrap_or_default() {
                println!("module: {}", m.display());
            }
            cx.quit();
        });
    }
    if std::env::args().any(|a| a == "--exit-after-start") {
        after(5, window);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;
    use space_hunter_core::scan::ScanError;
    use space_hunter_core::system::Relaunch;

    #[test]
    fn window_is_never_larger_than_the_screen() {
        let first = |w, h| first_size(Some(size(px(w), px(h))));
        assert_eq!(first(2560., 1400.), size(px(1360.), px(860.)));
        // 1366 x 768 with a taskbar, and Full HD at 200%.
        assert_eq!(first(1366., 720.), size(px(1360.), px(720.)));
        assert_eq!(first(960., 492.), size(px(960.), px(492.)));
        assert_eq!(first_size(None), size(px(1360.), px(860.)));
    }

    #[gpui::test]
    async fn window_opens(cx: &mut TestAppContext) {
        cx.update(gpui_component::init);
        // Nothing runs, so nothing is asked of this computer.
        let system = System {
            elevated: false,
            appearance: std::sync::Arc::new(Default::default),
            list: std::sync::Arc::new(|_| Vec::new()),
            duplicates: Arc::new(|_, _, _, _, _| unreachable!()),
            scan: std::sync::Arc::new(|_, _, _| Err(ScanError::NotNtfs)),
            session_user: std::sync::Arc::new(|| true),
            restart: std::sync::Arc::new(|_| Ok(Relaunch::Declined)),
            show: std::sync::Arc::new(|_| Ok(())),
            setup: std::sync::Arc::new(|_| Err(std::io::ErrorKind::Other.into())),
            context: std::sync::Arc::new(|_| unreachable!()),
            settings: std::sync::Arc::new(|_| unreachable!()),
            revert: std::sync::Arc::new(|_, _, _| unreachable!()),
            clean: std::sync::Arc::new(|_, _, _, _| unreachable!()),
            open_text: std::sync::Arc::new(|_| Ok(())),
            config: std::sync::Arc::new(|_| unreachable!()),
            create_config: std::sync::Arc::new(|| unreachable!()),
            snapshots: std::sync::Arc::new(crate::session::OnDisk),
            place: std::sync::Arc::new(crate::session::OnThisPc),
            updates: std::sync::Arc::new(crate::session::FromGitHub),
            now: std::sync::Arc::new(|| 0),
            free: |_| None,
            utc_offset: |_| 0,
            run: Box::new(|_, _| ()),
        };
        let window = cx
            .update(|cx| {
                cx.open_window(WindowOptions::default(), |window, cx| {
                    root(Look::default(), system, None, window, cx)
                })
            })
            .await
            .unwrap();
        cx.run_until_parked();
        window.update(cx, |_, _, _| ()).unwrap();
    }
}
