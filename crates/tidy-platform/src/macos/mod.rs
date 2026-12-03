//! Implémentation macOS (AppKit et CoreGraphics via objc2).

mod desktop_drag;
mod files;
mod glass;
mod login;
mod notify;
pub mod reopen;
mod screens;
mod session;
mod wallpaper;
mod watch;
mod window;

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use objc2_app_kit::NSEvent;
use objc2_foundation::NSLocale;
use raw_window_handle::HasWindowHandle;
use tidy_core::geometry::{Point, Rect};
use tidy_core::screen::Screen;

use crate::{
    Callback, DesktopPlatform, FileDragEnd, IconImage, LoginState, RectCallback, SessionCallback,
    SurfaceLevel,
};

pub struct MacPlatform;

impl DesktopPlatform for MacPlatform {
    fn screens(&self) -> Vec<Screen> {
        screens::list()
    }

    fn mouse_location(&self) -> Point {
        let p = NSEvent::mouseLocation();
        Point {
            x: p.x as f32,
            y: (screens::main_height() - p.y) as f32,
        }
    }

    fn make_desktop_surface(&self, window: &dyn HasWindowHandle, frame: Rect, level: SurfaceLevel) {
        window::make_surface(window, frame, level);
    }

    fn make_desktop_surface_titled(&self, title: &str, frame: Rect, level: SurfaceLevel) -> bool {
        window::make_surface_titled(title, frame, level)
    }

    fn desktop_icons_hidden(&self) -> bool {
        false
    }

    fn set_desktop_icons_hidden(&self, _hidden: bool) -> Result<()> {
        // Les icônes du Finder ne se masquent qu'en relançant le Finder (mode géré,
        // module `finder`) : pas pour un simple double-clic.
        anyhow::bail!("masquage rapide des icônes du Finder indisponible")
    }

    fn watch_desktop_double_click(&self, _on_double_click: Callback) -> bool {
        // Un moniteur global voit le double-clic et la fenêtre du Finder visée, mais
        // pas s'il tombe sur une icône ou sur le vide (il faudrait l'accessibilité,
        // donc une autorisation de plus) : on ne le propose pas.
        false
    }

    fn file_icon(&self, path: &Path, size_px: u32, _thumbnail: bool) -> Option<IconImage> {
        // Miniatures QuickLook : pas encore (l'icône du Finder montre déjà un aperçu
        // pour beaucoup de documents).
        files::file_icon(path, size_px)
            .inspect_err(|e| log::debug!("icône de {} : {e:#}", path.display()))
            .ok()
    }

    fn start_file_drag(&self, window_title: &str, paths: &[PathBuf]) -> Result<FileDragEnd> {
        let started = files::start_drag(window_title, paths)?;
        Ok(if started {
            FileDragEnd::Done
        } else {
            FileDragEnd::Unavailable
        })
    }

    fn trash(&self, paths: &[PathBuf]) -> Result<()> {
        crate::recycle::move_to_trash(paths)
    }

    fn watch_screens(&self, on_change: Callback) -> bool {
        watch::watch_screens(on_change)
    }

    fn raise_desktop_surface(&self, title: &str, raised: bool) {
        window::raise(title, raised);
    }

    fn bring_surface_forward(&self, title: &str) {
        window::bring_forward(title);
    }

    fn set_desktop_menu(&self, _create_box: Option<&str>, _open: Option<&str>) -> Result<()> {
        // Le menu du bureau du Finder ne s'étend que par une extension Finder signée :
        // hors de portée pour l'instant.
        Ok(())
    }

    fn open(&self, path: &Path) -> Result<()> {
        run_open(&[path.as_os_str()])
    }

    fn reveal(&self, path: &Path) -> Result<()> {
        run_open(&["-R".as_ref(), path.as_os_str()])
    }

    fn preferred_languages(&self) -> Vec<String> {
        NSLocale::preferredLanguages()
            .iter()
            .map(|s| s.to_string())
            .collect()
    }

    fn login_item(&self) -> LoginState {
        login::state()
    }

    fn set_login_item(&self, enabled: bool) -> Result<LoginState> {
        login::set(enabled)
    }

    // --- Lot M ---

    fn watch_desktop_drag(&self, on_rect: RectCallback) -> bool {
        desktop_drag::watch_drag(on_rect)
    }

    fn set_window_glass(&self, title: &str, enabled: bool, corner_radius: f32) -> bool {
        glass::set_glass(title, enabled, corner_radius)
    }

    // --- Lot H ---

    fn notify(&self, title: &str, body: &str, sound: bool) -> bool {
        notify::notify(title, body, sound)
    }

    // --- Lot F (boîte privée). ---

    fn watch_session(&self, on_event: SessionCallback) -> bool {
        session::watch_session(on_event)
    }

    fn idle_seconds(&self) -> Option<f64> {
        session::idle_seconds()
    }

    // --- Lot J : fonds d'écran (`wallpaper.rs`). ---

    fn wallpaper_snapshot(&self) -> Option<tidy_core::settings::wallpaper::OriginalWallpaper> {
        wallpaper::snapshot()
    }

    fn set_wallpaper(
        &self,
        screen: Option<&tidy_core::screen::ScreenId>,
        image: &Path,
        fit: tidy_core::settings::wallpaper::Fit,
        background: [u8; 3],
    ) -> Result<()> {
        wallpaper::set(screen, image, fit, background)
    }

    fn restore_wallpaper(
        &self,
        original: &tidy_core::settings::wallpaper::OriginalWallpaper,
    ) -> Result<()> {
        wallpaper::restore(original)
    }

    fn system_activity(&self) -> crate::SystemActivity {
        wallpaper::activity()
    }
}

/// `open` de macOS : app par défaut, ou Finder avec `-R`.
fn run_open(args: &[&std::ffi::OsStr]) -> Result<()> {
    let status = std::process::Command::new("/usr/bin/open")
        .args(args)
        .status()
        .context("lancement de open")?;
    anyhow::ensure!(status.success(), "open a échoué ({status})");
    Ok(())
}
