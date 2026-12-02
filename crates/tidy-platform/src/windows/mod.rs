//! Implémentation Windows (10 et 11), via `windows-sys`.
//!
//! - [`screens`] : écrans, identifiant stable, échelle par écran ;
//! - [`window`] : fenêtres posées sur le bureau (Win+D, ordre des fenêtres) ;
//! - [`desktop`] : icônes de l'Explorateur, double-clic et rectangle sur le bureau ;
//! - [`icons`] : positions des icônes (rangées = déplacées hors de l'écran) ;
//! - [`shell`] : icônes des fichiers, menu contextuel et glisser-déposer du Shell ;
//! - [`watch`] : changements d'écrans ;
//! - [`registry`] : menu contextuel du bureau, démarrage avec la session ;
//! - [`glass`] : fond « verre dépoli » des boîtes (lot M).
//! - [`notify`] : notifications (toasts), lot H.
//! - [`session`] : verrouillage de la session, veille, inactivité (lot F).
//! - [`wallpaper`] : fonds d'écran (lot J).
//! - [`install`] : installation et désinstallation (lot K).
//! - [`sizing`] : redimensionnement des boîtes par colonnes et lignes entières.

mod desktop;
mod glass;
mod icons;
pub(crate) mod install;
mod notify;
pub(crate) mod registry;
mod screens;
mod session;
mod shell;
mod sizing;
mod wallpaper;
mod watch;
mod window;

use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};

use anyhow::Result;
use raw_window_handle::HasWindowHandle;
use tidy_core::geometry::{Point, Rect};
use tidy_core::screen::Screen;
use windows_sys::Win32::Foundation::{HWND, LPARAM};
use windows_sys::Win32::Globalization::GetUserDefaultLocaleName;
use windows_sys::Win32::UI::Shell::{
    SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, ShellExecuteExW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    ASFW_ANY, AllowSetForegroundWindow, EnumWindows, GetWindowThreadProcessId, IsWindowVisible,
    SW_SHOWNORMAL, SetForegroundWindow,
};
use windows_sys::core::BOOL;

use crate::convert::{OpenRetry, open_retry};
use crate::{
    Callback, DesktopPlatform, FileDragEnd, IconImage, LoginState, RectCallback, ResizeStep,
    SessionCallback, SurfaceLevel,
};

pub struct WindowsPlatform;

/// Texte UTF-16 terminé par un zéro, pour les API « W ».
pub(crate) fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Texte d'un tampon UTF-16 terminé par un zéro.
pub(crate) fn from_wide(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

impl DesktopPlatform for WindowsPlatform {
    fn screens(&self) -> Vec<Screen> {
        screens::monitors().into_iter().map(|m| m.screen).collect()
    }

    fn mouse_location(&self) -> Point {
        screens::mouse_location()
    }

    fn make_desktop_surface(&self, window: &dyn HasWindowHandle, frame: Rect, level: SurfaceLevel) {
        match window::hwnd(window) {
            Some(hwnd) => window::make_surface(hwnd, frame, level),
            None => log::warn!("surface du bureau : fenêtre native introuvable"),
        }
    }

    fn make_desktop_surface_titled(&self, title: &str, frame: Rect, level: SurfaceLevel) -> bool {
        match window::find_titled(title) {
            Some(hwnd) => {
                window::make_surface(hwnd, frame, level);
                true
            }
            None => false,
        }
    }

    fn desktop_icons_hidden(&self) -> bool {
        desktop::icons_hidden()
    }

    fn set_desktop_icons_hidden(&self, hidden: bool) -> Result<()> {
        desktop::set_icons_hidden(hidden)
    }

    fn watch_desktop_double_click(&self, on_double_click: Callback) -> bool {
        desktop::watch_double_click(on_double_click)
    }

    fn set_desktop_menu(&self, create_box: Option<&str>, open: Option<&str>) -> Result<()> {
        registry::set_desktop_menu(create_box, open)
    }

    fn desktop_icon_positions(&self) -> Option<&'static dyn tidy_core::icon_stash::DesktopIcons> {
        Some(&icons::ExplorerIcons)
    }

    fn file_icon(&self, path: &Path, size_px: u32, thumbnail: bool) -> Option<IconImage> {
        shell::file_icon(path, size_px, thumbnail)
            .inspect_err(|e| log::info!("icône de {} : {e:#}", path.display()))
            .ok()
    }

    fn show_file_menu(&self, window_title: &str, paths: &[PathBuf]) -> Result<bool> {
        shell::show_menu(window_title, paths)
    }

    fn start_file_drag(&self, window_title: &str, paths: &[PathBuf]) -> Result<FileDragEnd> {
        shell::start_drag(window_title, paths)
    }

    fn trash(&self, paths: &[PathBuf]) -> Result<()> {
        crate::recycle::move_to_trash(paths)
    }

    fn watch_screens(&self, on_change: Callback) -> bool {
        watch::watch_screens(on_change)
    }

    fn watch_desktop_drag(&self, on_rect: RectCallback) -> bool {
        desktop::watch_drag(on_rect)
    }

    fn watch_desktop_icon_drop(&self, on_drop: crate::IconDropCallback) -> bool {
        desktop::watch_icon_drop(on_drop)
    }

    fn watch_desktop_icon_move(&self, on_move: Callback) -> bool {
        desktop::watch_icon_move(on_move)
    }

    fn stop_desktop_watch(&self) {
        desktop::unhook();
    }

    fn set_resize_step(&self, title: &str, step: Option<ResizeStep>) -> bool {
        sizing::set_step(title, step)
    }

    fn raise_desktop_surface(&self, title: &str, raised: bool) {
        match window::find_titled(title) {
            Some(hwnd) => window::raise(hwnd, raised),
            None => log::debug!("accès rapide : fenêtre « {title} » introuvable"),
        }
    }

    fn open(&self, path: &Path) -> Result<()> {
        let text = path.to_string_lossy();
        // Élément système (Corbeille, Ce PC…) : son nom d'analyse `::{CLSID}`, ouvert
        // par l'Explorateur avec le préfixe `shell:`.
        if text.starts_with("::{") {
            std::process::Command::new("explorer.exe")
                .arg(format!("shell:{text}"))
                .spawn()?;
            return Ok(());
        }
        let file = wide(&text);
        // Dossier de travail, comme depuis l'Explorateur (scripts `.bat`).
        let dir = shell::working_dir(path).map(|d| wide(&d.to_string_lossy()));
        let started = std::time::Instant::now();
        // Premier essai sans message d'erreur de Windows : il peut y en avoir un second.
        let mut result = shell_execute(&file, dir.as_deref(), dir.is_some());
        if let Err(e) = &result
            && dir.is_some()
        {
            match open_retry(e.raw_os_error(), started.elapsed()) {
                // Dossier injoignable (lecteur ou partage réseau, VPN, variable
                // d'environnement inconnue de Tidy) : nouvel essai sans, comme
                // l'Explorateur qui lance quand même le raccourci.
                OpenRetry::WithoutDir => {
                    log::info!(
                        "ouverture de {} avec son dossier de travail refusée ({e}) : nouvel essai sans",
                        path.display()
                    );
                    result = shell_execute(&file, None, false);
                }
                // Sans appli associée : Windows propose lui-même « Ouvrir avec ».
                OpenRetry::ShowError => {
                    result = shell_execute(&file, dir.as_deref(), false);
                }
                // Refus de l'utilisateur, autre erreur ou premier essai déjà long : rien
                // à gagner à recommencer.
                OpenRetry::No => {}
            }
        }
        let took = started.elapsed();
        if took >= std::time::Duration::from_secs(2) {
            log::warn!(
                "ouverture de {} : Windows a mis {} ms (réseau, VPN, contrôle de sécurité ?)",
                path.display(),
                took.as_millis()
            );
        }
        result.map_err(|e| anyhow::anyhow!("ouverture de {} impossible ({e})", path.display()))
    }

    fn reveal(&self, path: &Path) -> Result<()> {
        // `explorer /select,"chemin"` : l'Explorateur lit lui-même ses arguments, sans
        // les règles de guillemets habituelles, d'où `raw_arg`.
        std::process::Command::new("explorer.exe")
            .raw_arg(format!("/select,\"{}\"", path.display()))
            .spawn()?;
        Ok(())
    }

    fn preferred_languages(&self) -> Vec<String> {
        let mut buf = [0u16; 85];
        // SAFETY: tampon local, sa taille est passée à l'API (LOCALE_NAME_MAX_LENGTH).
        let n = unsafe { GetUserDefaultLocaleName(buf.as_mut_ptr(), buf.len() as i32) };
        if n > 0 {
            vec![from_wide(&buf)]
        } else {
            Vec::new()
        }
    }

    fn login_item(&self) -> LoginState {
        registry::login_state()
    }

    fn set_login_item(&self, enabled: bool) -> Result<LoginState> {
        registry::set_login(enabled)
    }

    // --- Lot M ---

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

    fn refresh_wallpaper(&self) {
        wallpaper::refresh();
    }

    fn attach_wallpaper_window(&self, window: &dyn HasWindowHandle, frame: Rect) -> bool {
        window::hwnd(window).is_some_and(|hwnd| wallpaper::attach(hwnd, frame))
    }

    fn system_activity(&self) -> crate::SystemActivity {
        wallpaper::activity()
    }
}

/// `ShellExecuteExW` (verbe « ouvrir ») sur `file`, dans le dossier `dir` s'il est
/// donné (chaînes UTF-16 terminées par un zéro). Attend la fin du lancement. `quiet` :
/// sans message d'erreur de Windows (un autre essai suit).
fn shell_execute(file: &[u16], dir: Option<&[u16]>, quiet: bool) -> std::io::Result<()> {
    // Le Shell s'appuie sur COM (extensions, raccourcis) : ce fil peut être neuf (fil
    // d'ouverture éphémère), la session COM est refermée à la fin. L'erreur est lue
    // avant (expression finale).
    let _com = icons::ComGuard::init();
    let verb = wide("open");
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        // Attendre la fin du lancement : l'appelant peut être un fil éphémère.
        fMask: SEE_MASK_NOASYNC | if quiet { SEE_MASK_FLAG_NO_UI } else { 0 },
        lpVerb: verb.as_ptr(),
        lpFile: file.as_ptr(),
        lpDirectory: dir.map_or(std::ptr::null(), <[u16]>::as_ptr),
        nShow: SW_SHOWNORMAL,
        ..Default::default()
    };
    // SAFETY: l'appli lancée peut passer au premier plan (Tidy a reçu le clic) ;
    // simple autorisation, sans pointeur.
    unsafe { AllowSetForegroundWindow(ASFW_ANY) };
    // SAFETY: structure initialisée ci-dessus ; ses chaînes, terminées par un zéro,
    // vivent jusqu'à la fin de l'appel.
    if unsafe { ShellExecuteExW(&mut info) } != 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

/// Ramène devant une fenêtre visible du processus `pid`. Windows peut le refuser si
/// l'agent n'a pas reçu la dernière entrée de l'utilisateur.
pub fn activate_process(pid: u32) -> bool {
    struct Search {
        pid: u32,
        found: HWND,
    }
    unsafe extern "system" fn visit(hwnd: HWND, data: LPARAM) -> BOOL {
        // SAFETY: `data` est le `&mut Search` passé à EnumWindows ci-dessous.
        let search = unsafe { &mut *(data as *mut Search) };
        let mut owner = 0u32;
        // SAFETY: `hwnd` vient d'EnumWindows ; `owner` est une variable locale.
        unsafe { GetWindowThreadProcessId(hwnd, &mut owner) };
        // SAFETY: simple lecture d'état d'une fenêtre existante.
        if owner == search.pid && unsafe { IsWindowVisible(hwnd) } != 0 {
            search.found = hwnd;
            return 0;
        }
        1
    }
    let mut search = Search {
        pid,
        found: std::ptr::null_mut(),
    };
    // SAFETY: le rappel ne vit que pendant l'appel, comme `search`.
    unsafe { EnumWindows(Some(visit), &mut search as *mut Search as LPARAM) };
    if search.found.is_null() {
        return false;
    }
    // SAFETY: fenêtre trouvée ci-dessus, toujours vivante (au pire, l'appel échoue).
    unsafe { SetForegroundWindow(search.found) != 0 }
}
