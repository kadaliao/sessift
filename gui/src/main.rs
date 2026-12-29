//! sessift-gui: browse AI coding agent sessions on this machine and others.

mod app;
mod convo;
mod fonts;
mod images;
mod mac;
mod marks;
mod record;
mod service;
mod style;
mod thread;
mod zoom;

use clap::Parser;

fn main() -> eframe::Result {
    // The local index starts its background indexer as `<this program> index`.
    if std::env::args().nth(1).as_deref() == Some("index") {
        let cli = sessift::cli::Cli::parse();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("start the async runtime");
        let code = runtime
            .block_on(sessift::cli::run(cli))
            .unwrap_or_else(|err| {
                eprintln!("sessift-gui: {err:#}");
                1
            });
        std::process::exit(code);
    }
    extend_path();
    // A development screenshot run (see gui/README.md) must not take the keyboard from
    // whatever the user is typing in: the window floats on top without becoming active, so it
    // is drawn, and the app does not come to the front.
    let shot = std::env::var_os("SESSIFT_GUI_SHOT").is_some()
        || std::env::var_os("SESSIFT_GUI_RECORD").is_some();
    // SESSIFT_GUI_SIZE=<w>x<h> (points) for development runs: a recording sized for a video.
    let size = std::env::var("SESSIFT_GUI_SIZE")
        .ok()
        .and_then(|v| {
            let (w, h) = v.split_once('x')?;
            Some([w.parse::<f32>().ok()?, h.parse::<f32>().ok()?])
        })
        .unwrap_or([1280.0, 840.0]);
    let mut viewport = eframe::egui::ViewportBuilder::default();
    // Inside Sessift.app the Dock takes the bundle's icon; run bare (cargo run), it would show a
    // generic one.
    if !in_app_bundle()
        && let Ok(icon) = eframe::icon_data::from_png_bytes(include_bytes!("../macos/icon.png"))
    {
        viewport = viewport.with_icon(icon);
    }
    let options = eframe::NativeOptions {
        // The content runs up under a transparent title bar, as in Mail or Notes: the panes
        // draw their own top bars around the traffic lights.
        viewport: viewport
            .with_title("sessift")
            .with_inner_size(size)
            .with_min_inner_size([760.0, 480.0])
            .with_fullsize_content_view(true)
            .with_titlebar_shown(false)
            .with_title_shown(false)
            // See-through, so the sidebar can show the desktop blurred behind it.
            .with_transparent(cfg!(target_os = "macos"))
            .with_active(!shot)
            .with_mouse_passthrough(shot)
            .with_window_level(if shot {
                eframe::egui::WindowLevel::AlwaysOnTop
            } else {
                eframe::egui::WindowLevel::Normal
            }),
        event_loop_builder: shot.then(|| -> eframe::EventLoopBuilderHook {
            Box::new(|builder| {
                #[cfg(target_os = "macos")]
                {
                    use winit::platform::macos::EventLoopBuilderExtMacOS;
                    builder.with_activate_ignoring_other_apps(false);
                }
                #[cfg(not(target_os = "macos"))]
                let _ = builder;
            })
        }),
        // A screenshot run must not move or resize the window the user arranged.
        persist_window: !shot,
        ..Default::default()
    };
    eframe::run_native(
        "sessift",
        options,
        Box::new(|cc| {
            let ctx = cc.egui_ctx.clone();
            ctx.set_fonts(fonts::definitions());
            egui_extras::install_image_loaders(&ctx);
            mac::apply(&ctx);
            // A forced theme goes to the window too: its title bar and sidebar material follow
            // the window's appearance, not egui's.
            let forced = match std::env::var("SESSIFT_GUI_THEME").as_deref() {
                Ok("dark") => Some((eframe::egui::Theme::Dark, eframe::egui::SystemTheme::Dark)),
                Ok("light") => Some((eframe::egui::Theme::Light, eframe::egui::SystemTheme::Light)),
                _ => None,
            };
            if let Some((theme, window)) = forced {
                ctx.set_theme(theme);
                ctx.send_viewport_cmd(eframe::egui::ViewportCommand::SetTheme(window));
            }
            // A recording paints the sidebar itself: the material behind the window is not in
            // the pixels the app reads back.
            let vibrant = std::env::var_os("SESSIFT_GUI_RECORD").is_none() && vibrancy(cc);
            let service = service::Service::start(ctx)?;
            Ok(Box::new(app::App::new(service, vibrant)))
        }),
    )
}

/// Whether this program is the executable inside a macOS app bundle.
fn in_app_bundle() -> bool {
    std::env::current_exe().is_ok_and(|exe| exe.to_string_lossy().contains(".app/Contents/MacOS/"))
}

/// Started from Finder or the Dock, the app gets launchd's bare PATH; ssh may need tools from
/// Homebrew or ~/.local/bin (proxy commands), as it would in a terminal.
fn extend_path() {
    let home = std::env::var("HOME").unwrap_or_default();
    let mut dirs: Vec<String> = std::env::var("PATH")
        .unwrap_or_default()
        .split(':')
        .filter(|d| !d.is_empty())
        .map(str::to_string)
        .collect();
    for extra in [
        format!("{home}/.local/bin"),
        "/opt/homebrew/bin".into(),
        "/usr/local/bin".into(),
        "/usr/bin".into(),
        "/bin".into(),
    ] {
        if !dirs.contains(&extra) {
            dirs.push(extra);
        }
    }
    // SAFETY: called before any other thread starts.
    unsafe { std::env::set_var("PATH", dirs.join(":")) };
}

/// The sidebar material behind the window (as in Finder or Mail); says whether it took.
///
/// The effect view goes into the window's frame view, behind the view egui draws in, so it
/// shows through wherever egui leaves the window clear (the sidebar).
#[cfg(target_os = "macos")]
fn vibrancy(cc: &eframe::CreationContext) -> bool {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{
        NSAutoresizingMaskOptions, NSView, NSVisualEffectBlendingMode, NSVisualEffectMaterial,
        NSVisualEffectState, NSVisualEffectView, NSWindowOrderingMode,
    };
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    let Ok(handle) = cc.window_handle() else {
        return false;
    };
    let RawWindowHandle::AppKit(appkit) = handle.as_raw() else {
        return false;
    };
    let Some(mtm) = MainThreadMarker::new() else {
        return false;
    };
    // SAFETY: the handle's view is the live NSView of the window being created, and we are
    // on the main thread; its superview is the window's frame view.
    let view: &NSView = unsafe { appkit.ns_view.cast().as_ref() };
    let Some(frame) = (unsafe { view.superview() }) else {
        return false;
    };
    let effect = NSVisualEffectView::initWithFrame(mtm.alloc(), frame.bounds());
    effect.setAutoresizingMask(
        NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable,
    );
    effect.setMaterial(NSVisualEffectMaterial::Sidebar);
    effect.setBlendingMode(NSVisualEffectBlendingMode::BehindWindow);
    effect.setState(NSVisualEffectState::FollowsWindowActiveState);
    frame.addSubview_positioned_relativeTo(&effect, NSWindowOrderingMode::Below, Some(view));
    true
}

#[cfg(not(target_os = "macos"))]
fn vibrancy(_: &eframe::CreationContext) -> bool {
    false
}
