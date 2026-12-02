//! Bureau de l'Explorateur : ses icônes, le double-clic et le rectangle de sélection
//! sur une zone vide.
//!
//! Les icônes du bureau sont une liste (`SysListView32`, nommée « FolderView ») dans
//! `SHELLDLL_DefView`, elle-même dans `Progman` ou, selon la version de Windows et le
//! fond d'écran, dans une fenêtre `WorkerW`. Masquer cette liste masque toutes les
//! icônes, sans rien écrire sur le disque ni injecter de code dans l'Explorateur ; un
//! redémarrage de l'Explorateur ou de la session les rend toujours.
//!
//! Double-clic : un crochet souris bas niveau (`WH_MOUSE_LL`, sans DLL) repère deux
//! clics rapprochés sur le bureau. Clic sur une icône ou sur le vide ? Un clic sur le
//! vide désélectionne tout : un court instant après, la liste n'a plus d'élément
//! sélectionné. C'est le seul cas qui déclenche le rappel.
//!
//! Rectangle de sélection (« dessiner une boîte ») : le même crochet suit l'appui et
//! le relâchement du bouton gauche. Heuristique pour ne pas le confondre avec le
//! déplacement d'une icône :
//! 1. l'appui tombe sur le bureau de l'Explorateur, **icônes visibles** ;
//! 2. juste après l'appui (`PRESS_DELAY`), la liste n'a **aucun élément
//!    sélectionné** : un appui sur une icône la sélectionne aussitôt (et elle reste
//!    sélectionnée pendant qu'on la déplace) ; un appui sur le vide désélectionne tout,
//!    avant que le rectangle n'ait le temps d'attraper une icône ;
//! 3. au relâchement, le rectangle fait au moins `MIN_SELECTION_SIDE` points de large
//!    et de haut.
//!
//! Limites voulues (mieux vaut rater une proposition que proposer à tort) : un
//! rectangle tracé très vite (icône attrapée avant la vérification) ou avec Ctrl (la
//! sélection précédente reste) n'est pas signalé, ni un rectangle tracé icônes
//! masquées.
//!
//! Icônes lâchées hors du bureau : la Corbeille, Ce PC… ne se déposent pas comme des
//! fichiers (aucun chemin), une boîte ne les reçoit donc pas par le glisser-déposer du
//! système. Le même crochet repère l'appui sur une icône (sélection non vide juste
//! après), puis le relâchement assez loin, hors du bureau : les icônes sélectionnées à
//! ce moment sont celles qui ont été glissées.
//!
//! Icônes déplacées sur le bureau : l'Explorateur peut alors remettre à l'écran les
//! icônes rangées par Tidy (hors de l'écran). Un relâchement assez loin, sur le bureau,
//! après un appui sur une icône, le signale pour qu'elles soient aussitôt remasquées.

use std::sync::Mutex;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::Duration;

use anyhow::{Result, bail};
use tidy_core::geometry::{Point, Rect};
use tidy_core::icon_stash::IconPos;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::ScreenToClient;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, EnumWindows, FindWindowExW, FindWindowW, GA_ROOT, GetAncestor, GetClassNameW,
    GetClientRect, GetMessageW, GetSystemMetrics, HHOOK, IsWindowVisible, MSG, MSLLHOOKSTRUCT,
    SM_CXDOUBLECLK, SM_CXICONSPACING, SM_CYDOUBLECLK, SM_CYICONSPACING, SMTO_ABORTIFHUNG, SW_HIDE,
    SW_SHOW, SendMessageTimeoutW, SetWindowsHookExW, ShowWindowAsync, UnhookWindowsHookEx,
    WH_MOUSE_LL, WM_LBUTTONDOWN, WM_LBUTTONUP, WindowFromPoint,
};
use windows_sys::core::BOOL;

use super::{from_wide, screens, wide};
use crate::convert::{MIN_SELECTION_SIDE, empty_click, selection_rect};
use crate::{Callback, IconDropCallback, RectCallback};

/// `LVM_GETSELECTEDCOUNT` (commctrl.h).
const LVM_GETSELECTEDCOUNT: u32 = 0x1032;
/// Délai avant de lire la sélection : le temps que l'Explorateur traite le clic.
const SELECTION_DELAY: Duration = Duration::from_millis(80);
/// Délai avant de lire la sélection après un appui (rectangle) : assez pour que
/// l'Explorateur ait traité l'appui, assez court pour que le rectangle n'ait pas encore
/// attrapé d'icône.
const PRESS_DELAY: Duration = Duration::from_millis(60);
/// Distance minimale (pixels) entre l'appui et le relâchement pour un glisser d'icône.
const ICON_DRAG_MIN: i32 = 8;

pub(super) fn class_of(hwnd: HWND) -> String {
    let mut buf = [0u16; 64];
    // SAFETY: tampon local, taille passée à l'API ; `hwnd` peut être nul (échec sans
    // effet).
    let n = unsafe { GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
    if n <= 0 {
        return String::new();
    }
    from_wide(&buf[..n as usize])
}

fn child(parent: HWND, class: &str) -> HWND {
    let class = wide(class);
    // SAFETY: nom de classe terminé par un zéro ; parent nul = fenêtres de premier
    // niveau.
    unsafe {
        FindWindowExW(
            parent,
            std::ptr::null_mut(),
            class.as_ptr(),
            std::ptr::null(),
        )
    }
}

/// `SHELLDLL_DefView` du bureau : dans `Progman`, sinon dans une `WorkerW`.
fn def_view() -> HWND {
    let progman_class = wide("Progman");
    // SAFETY: nom de classe terminé par un zéro.
    let progman = unsafe { FindWindowW(progman_class.as_ptr(), std::ptr::null()) };
    let view = child(progman, "SHELLDLL_DefView");
    if !view.is_null() {
        return view;
    }
    unsafe extern "system" fn visit(hwnd: HWND, data: LPARAM) -> BOOL {
        let class = wide("SHELLDLL_DefView");
        // SAFETY: nom terminé par un zéro ; `hwnd` vient d'EnumWindows.
        let view =
            unsafe { FindWindowExW(hwnd, std::ptr::null_mut(), class.as_ptr(), std::ptr::null()) };
        if view.is_null() {
            return 1;
        }
        // SAFETY: `data` est le `&mut HWND` passé à EnumWindows ci-dessous.
        unsafe { *(data as *mut HWND) = view };
        0
    }
    let mut found: HWND = std::ptr::null_mut();
    // SAFETY: le rappel ne vit que pendant l'appel, comme `found`.
    unsafe { EnumWindows(Some(visit), &mut found as *mut HWND as LPARAM) };
    found
}

/// Liste des icônes du bureau (`FolderView`).
fn folder_view() -> HWND {
    child(def_view(), "SysListView32")
}

pub fn icons_hidden() -> bool {
    let view = folder_view();
    // SAFETY: simple lecture de l'état d'une fenêtre (nulle : faux).
    !view.is_null() && unsafe { IsWindowVisible(view) } == 0
}

pub fn set_icons_hidden(hidden: bool) -> Result<()> {
    let view = folder_view();
    if view.is_null() {
        bail!("liste des icônes du bureau introuvable");
    }
    // Version « async » : la demande est postée à l'Explorateur, sans attendre qu'il la
    // traite. ShowWindow, d'un processus à l'autre, attendrait sa réponse : un
    // Explorateur occupé (OneDrive, réseau) bloquerait le fil de l'agent.
    // SAFETY: fenêtre de l'Explorateur trouvée ci-dessus ; simple demande de montrer ou
    // cacher, sans pointeur.
    unsafe { ShowWindowAsync(view, if hidden { SW_HIDE } else { SW_SHOW }) };
    Ok(())
}

/// La fenêtre sous le clic fait-elle partie du bureau de l'Explorateur ? Même fenêtre
/// racine que la vue du bureau (`SHELLDLL_DefView`), ou `Progman` : une liste
/// d'icônes d'une vieille boîte Ouvrir/Enregistrer, ou une autre `WorkerW`, n'en font
/// pas partie. Lit les fenêtres de l'Explorateur : jamais dans le crochet souris.
fn is_desktop(hwnd: HWND) -> bool {
    if hwnd.is_null() {
        return false;
    }
    if class_of(hwnd) == "Progman" {
        return true;
    }
    let view = def_view();
    if view.is_null() {
        return false;
    }
    // SAFETY: simples lectures de la hiérarchie de fenêtres existantes (nulle si
    // l'une a disparu entre-temps).
    let (root, desktop) = unsafe { (GetAncestor(hwnd, GA_ROOT), GetAncestor(view, GA_ROOT)) };
    !root.is_null() && root == desktop
}

/// Le point (pixels physiques) est-il sur le bureau de l'Explorateur ?
pub(super) fn is_desktop_at(p: POINT) -> bool {
    // SAFETY: point quelconque ; renvoie une fenêtre ou nul.
    is_desktop(unsafe { WindowFromPoint(p) })
}

/// Position d'une icône lâchée en `at` (points), en coordonnées de la liste des
/// icônes, décalée de `index` places vers le bas : sous la souris, dans la liste.
pub(super) fn icon_spot(at: Point, index: usize) -> Option<IconPos> {
    let view = folder_view();
    if view.is_null() {
        return None;
    }
    let (x, y, _, _) = screens::to_physical(Rect::new(at.x, at.y, 1.0, 1.0));
    let mut p = POINT { x, y };
    let mut client = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    // SAFETY: fenêtre de l'Explorateur (au pire, l'appel échoue) ; sortie locale.
    if unsafe { ScreenToClient(view, &mut p) } == 0 {
        return None;
    }
    // SAFETY: idem.
    if unsafe { GetClientRect(view, &mut client) } == 0 {
        return None;
    }
    // SAFETY: lecture d'un réglage du système, sans pointeur.
    let w = unsafe { GetSystemMetrics(SM_CXICONSPACING) };
    // SAFETY: idem.
    let h = unsafe { GetSystemMetrics(SM_CYICONSPACING) };
    Some(spot_in(p, index, (w, h), (client.right, client.bottom)))
}

/// Calcul de [`icon_spot`] : `p` dans la liste, cases de taille `cell`, liste de
/// taille `size`. L'icône est centrée sous la souris et reste dans la liste.
fn spot_in(p: POINT, index: usize, cell: (i32, i32), size: (i32, i32)) -> IconPos {
    let (w, h) = (cell.0.max(1), cell.1.max(1));
    let x = (p.x - w / 2).clamp(0, (size.0 - w).max(0));
    let top = p.y - h / 3 + h * index as i32;
    let y = top.clamp(0, (size.1 - h).max(0));
    IconPos { x, y }
}

/// Aucune icône sélectionnée (ou icônes masquées) : le double-clic était sur le vide.
/// Explorateur sans réponse dans le délai : faux (voir [`empty_click`]).
fn nothing_selected() -> bool {
    let view = folder_view();
    // SAFETY: lecture de l'état d'une fenêtre (nulle : faux).
    let visible = !view.is_null() && unsafe { IsWindowVisible(view) } != 0;
    empty_click(visible, if visible { count_in(view) } else { None })
}

/// Nombre d'icônes sélectionnées ; `None` si les icônes sont masquées ou si
/// l'Explorateur ne répond pas.
fn selected_count() -> Option<usize> {
    let view = folder_view();
    // SAFETY: lecture de l'état d'une fenêtre (nulle : faux).
    if view.is_null() || unsafe { IsWindowVisible(view) } == 0 {
        return None;
    }
    count_in(view)
}

/// Nombre d'icônes sélectionnées dans la liste `view` ; `None` si l'Explorateur ne
/// répond pas dans le délai.
fn count_in(view: HWND) -> Option<usize> {
    let mut count = 0usize;
    // SAFETY: message sans pointeur (aucune mémoire à partager entre processus) ; délai
    // court si l'Explorateur ne répond pas.
    let ok = unsafe {
        SendMessageTimeoutW(
            view,
            LVM_GETSELECTEDCOUNT,
            0,
            0,
            SMTO_ABORTIFHUNG,
            200,
            &mut count,
        )
    };
    (ok != 0).then_some(count)
}

static ON_DOUBLE_CLICK: OnceLock<Callback> = OnceLock::new();
/// Dernier clic sur le bureau : (heure en ms, position).
static LAST_CLICK: Mutex<Option<(u32, POINT)>> = Mutex::new(None);

static ON_DRAG: OnceLock<RectCallback> = OnceLock::new();
static ON_ICON_DROP: OnceLock<IconDropCallback> = OnceLock::new();
static ON_ICON_MOVE: OnceLock<Callback> = OnceLock::new();
/// Appui en cours sur le bureau, candidat au rectangle de sélection (sur le vide) ou au
/// glisser d'icônes (sur une icône).
static PRESS: Mutex<Option<Press>> = Mutex::new(None);
/// Numéro du dernier appui (pour ignorer une vérification arrivée trop tard).
static PRESS_ID: AtomicU64 = AtomicU64::new(0);

struct Press {
    id: u64,
    /// Position de l'appui, en pixels physiques.
    start: POINT,
    /// Sélection vide juste après l'appui ? `None` : pas encore vérifié.
    on_empty: Option<bool>,
    /// Icônes visibles et au moins une sélectionnée juste après l'appui : l'appui est
    /// tombé sur une icône.
    on_icon: bool,
}

/// Deux clics forment-ils un double-clic (délai et distance du système) ?
fn is_double(
    first: (u32, POINT),
    second: (u32, POINT),
    max_ms: u32,
    max_dx: i32,
    max_dy: i32,
) -> bool {
    second.0.wrapping_sub(first.0) <= max_ms
        && (second.1.x - first.1.x).abs() <= max_dx / 2
        && (second.1.y - first.1.y).abs() <= max_dy / 2
}

/// Double-clic : deuxième clic proche du premier, puis vérification à part.
fn on_double_click_press(on_desktop: bool, click: (u32, POINT)) {
    if ON_DOUBLE_CLICK.get().is_none() {
        return;
    }
    let mut last = LAST_CLICK.lock().unwrap_or_else(|p| p.into_inner());
    if !on_desktop {
        *last = None;
        return;
    }
    // SAFETY: fonctions sans argument ni effet de bord.
    let (max_ms, dx, dy) = unsafe {
        (
            GetDoubleClickTime(),
            GetSystemMetrics(SM_CXDOUBLECLK),
            GetSystemMetrics(SM_CYDOUBLECLK),
        )
    };
    match *last {
        Some(first) if is_double(first, click, max_ms, dx, dy) => {
            *last = None;
            // Ne pas bloquer le crochet : la vérification se fait à part.
            std::thread::spawn(|| {
                std::thread::sleep(SELECTION_DELAY);
                if nothing_selected()
                    && let Some(callback) = ON_DOUBLE_CLICK.get()
                {
                    callback();
                }
            });
        }
        _ => *last = Some(click),
    }
}

/// Appui : candidat au rectangle si le bureau est visé. La sélection est lue à part, un
/// court instant après (le crochet ne doit pas attendre l'Explorateur).
fn on_drag_press(on_desktop: bool, start: POINT) {
    if !watching_release() {
        return;
    }
    let mut press = PRESS.lock().unwrap_or_else(|p| p.into_inner());
    if !on_desktop {
        *press = None;
        return;
    }
    let id = PRESS_ID.fetch_add(1, Ordering::Relaxed) + 1;
    *press = Some(Press {
        id,
        start,
        on_empty: None,
        on_icon: false,
    });
    std::thread::spawn(move || {
        // D'abord la position : y a-t-il une icône sous l'appui ? Ne dépend pas de la
        // vitesse de l'Explorateur.
        let hit = icon_under(start);
        std::thread::sleep(PRESS_DELAY);
        let count = selected_count();
        let mut press = PRESS.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(p) = press.as_mut()
            && p.id == id
        {
            match hit {
                Some(on_icon) => {
                    p.on_icon = on_icon;
                    p.on_empty = Some(!on_icon);
                }
                // Position illisible : d'après la sélection, comme avant.
                None => {
                    p.on_empty = Some(count == Some(0));
                    p.on_icon = count.is_some_and(|n| n > 0);
                }
            }
        }
    });
}

/// Une icône du bureau est-elle sous ce point de l'écran (pixels physiques) ? `None` :
/// impossible à dire (icônes masquées, Explorateur injoignable).
fn icon_under(p: POINT) -> Option<bool> {
    let view = folder_view();
    // SAFETY: lecture de l'état d'une fenêtre (nulle : faux).
    if view.is_null() || unsafe { IsWindowVisible(view) } == 0 {
        return None;
    }
    let mut client = p;
    // SAFETY: fenêtre de l'Explorateur (au pire, l'appel échoue) ; sortie locale.
    if unsafe { ScreenToClient(view, &mut client) } == 0 {
        return None;
    }
    super::icons::icon_at(client.x, client.y)
        .inspect_err(|e| log::debug!("icône sous l'appui : {e:#}"))
        .ok()
}

/// Relâchement : rectangle signalé si l'appui était sur le vide et assez loin ; icônes
/// lâchées si l'appui était sur une icône.
fn on_drag_release(end: POINT) {
    let Some(press) = PRESS.lock().unwrap_or_else(|p| p.into_inner()).take() else {
        return;
    };
    if press.on_icon {
        on_icon_release(press.start, end);
        return;
    }
    if press.on_empty.is_none() {
        // Appui pas encore classé (Explorateur lent) : peut-être une icône déplacée sur
        // le bureau. Le signaler ne coûte qu'une vérification des icônes rangées.
        if far(press.start, end) && is_desktop_at(end) {
            icon_moved();
        }
        return;
    }
    if press.on_empty != Some(true) || ON_DRAG.get().is_none() {
        return;
    }
    // Conversion en points (énumère les écrans) et rappel hors du crochet.
    std::thread::spawn(move || {
        let start = screens::to_points(press.start);
        let end = screens::to_points(end);
        if let Some(rect) = selection_rect(start, end, MIN_SELECTION_SIDE)
            && let Some(callback) = ON_DRAG.get()
        {
            callback(rect);
        }
    });
}

/// Un rappel attend-il le relâchement du bouton ?
fn watching_release() -> bool {
    ON_DRAG.get().is_some() || ON_ICON_DROP.get().is_some() || ON_ICON_MOVE.get().is_some()
}

/// Relâchement assez loin de l'appui pour un glisser d'icône ?
fn far(start: POINT, end: POINT) -> bool {
    (end.x - start.x).abs() >= ICON_DRAG_MIN || (end.y - start.y).abs() >= ICON_DRAG_MIN
}

/// Une icône a (peut-être) été déplacée sur le bureau : la disposition gardée ne vaut
/// plus, et l'application est prévenue.
fn icon_moved() {
    super::icons::forget_layout();
    if let Some(callback) = ON_ICON_MOVE.get() {
        callback();
    }
}

/// Icônes glissées depuis le bureau puis lâchées assez loin : sur le bureau, le
/// déplacement est signalé ; ailleurs, les icônes sélectionnées (celles qu'on a
/// glissées) sont lues à part, puis signalées.
fn on_icon_release(start: POINT, end: POINT) {
    if !far(start, end) {
        return;
    }
    if is_desktop_at(end) {
        icon_moved();
        return;
    }
    if ON_ICON_DROP.get().is_none() {
        return;
    }
    std::thread::spawn(move || {
        let names = match super::icons::selected() {
            Ok(names) => names,
            Err(e) => {
                log::info!("icônes glissées depuis le bureau : sélection illisible ({e:#})");
                return;
            }
        };
        if names.is_empty() {
            log::info!("icônes glissées depuis le bureau : aucune sélectionnée au lâcher");
            return;
        }
        log::info!("icônes glissées depuis le bureau : {names:?}");
        let at = screens::to_points(end);
        if let Some(callback) = ON_ICON_DROP.get() {
            callback(at, names);
        }
    });
}

/// Clic vu par le crochet, traité à part.
enum Click {
    /// Appui : (heure en ms, position en pixels physiques).
    Press(u32, POINT),
    /// Relâchement, à cette position.
    Release(POINT),
}

/// Fil qui traite les clics vus par le crochet. Le crochet lui-même ne fait que les
/// lui passer : Windows attend sa réponse avant de livrer **chaque** clic de la
/// session, et tout travail de plus (créer un fil, attendre un verrou du système
/// pendant qu'une extension de l'Explorateur se charge) retiendrait tous les clics.
static CLICKS: OnceLock<std::sync::mpsc::Sender<Click>> = OnceLock::new();

fn click_worker(rx: std::sync::mpsc::Receiver<Click>) {
    for click in rx {
        match click {
            Click::Press(time, pt) => {
                // SAFETY: point reçu du système ; renvoie une fenêtre ou nul.
                let on_desktop = is_desktop(unsafe { WindowFromPoint(pt) });
                on_double_click_press(on_desktop, (time, pt));
                on_drag_press(on_desktop, pt);
            }
            Click::Release(pt) => {
                if watching_release() {
                    on_drag_release(pt);
                }
            }
        }
    }
}

unsafe extern "system" fn mouse_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let msg = wparam as u32;
    if code >= 0
        && lparam != 0
        && (msg == WM_LBUTTONDOWN || msg == WM_LBUTTONUP)
        && let Some(clicks) = CLICKS.get()
    {
        // SAFETY: pour WH_MOUSE_LL, `lparam` pointe sur une MSLLHOOKSTRUCT valide pendant
        // l'appel.
        let info = unsafe { &*(lparam as *const MSLLHOOKSTRUCT) };
        let click = if msg == WM_LBUTTONDOWN {
            Click::Press(info.time, info.pt)
        } else {
            Click::Release(info.pt)
        };
        let _ = clicks.send(click);
    }
    // SAFETY: on passe le relais au crochet suivant, avec les mêmes arguments.
    unsafe { CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam) }
}

/// Crochet souris installé (`HHOOK`), 0 sinon ou une fois retiré.
static HOOK: AtomicUsize = AtomicUsize::new(0);

/// Retire le crochet souris (à l'arrêt) : un crochet bas niveau qui ne répond plus
/// ralentit la souris de toute la session. Il n'est pas réinstallé.
pub fn unhook() {
    let hook = HOOK.swap(0, Ordering::SeqCst);
    if hook != 0 {
        // SAFETY: crochet rendu par `SetWindowsHookExW` dans ce processus ; le `swap`
        // garantit qu'il n'est retiré qu'une fois.
        let ok = unsafe { UnhookWindowsHookEx(hook as HHOOK) };
        if ok == 0 {
            log::warn!("crochet souris non retiré");
        }
    }
}

/// Installe le crochet souris, une fois par processus, sur un thread à lui. Windows
/// attend la réponse d'un crochet bas niveau à **chaque** mouvement de la souris : sur
/// le thread de l'interface, occupé à dessiner les boîtes, toute la souris de la
/// session saccaderait. Ce thread ne fait que pomper ses messages.
fn install_hook() -> bool {
    static INSTALLED: OnceLock<bool> = OnceLock::new();
    *INSTALLED.get_or_init(|| {
        let (clicks, pending) = std::sync::mpsc::channel();
        let worker = std::thread::Builder::new()
            .name("tidy-clics-du-bureau".into())
            .spawn(move || click_worker(pending));
        if worker.is_err() || CLICKS.set(clicks).is_err() {
            log::warn!("fil des clics du bureau impossible à lancer");
            return false;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("tidy-crochet-souris".into())
            .spawn(move || hook_thread(&tx));
        let installed = spawned.is_ok() && rx.recv().unwrap_or(false);
        if !installed {
            log::warn!("crochet souris refusé : ni double-clic ni rectangle sur le bureau");
        }
        installed
    })
}

/// Thread du crochet : l'installe, prévient `installed`, puis pompe les messages
/// (condition des crochets bas niveau) jusqu'à la fin du processus.
fn hook_thread(installed: &std::sync::mpsc::Sender<bool>) {
    // SAFETY: crochet global bas niveau, procédure dans cet exécutable ; il reste
    // installé jusqu'à la fin du processus (ou `unhook`).
    let hook = unsafe {
        SetWindowsHookExW(
            WH_MOUSE_LL,
            Some(mouse_hook),
            GetModuleHandleW(std::ptr::null()),
            0,
        )
    };
    HOOK.store(hook as usize, Ordering::SeqCst);
    let _ = installed.send(!hook.is_null());
    if hook.is_null() {
        return;
    }
    // SAFETY: structure de sortie de `GetMessageW`, sans pointeur à respecter : des
    // zéros sont une valeur valide.
    let mut msg: MSG = unsafe { std::mem::zeroed() };
    // SAFETY: boucle de messages de ce thread ; `msg` est une sortie locale. Le crochet
    // est appelé pendant `GetMessageW`.
    while unsafe { GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) } > 0 {}
}

pub fn watch_double_click(on_double_click: Callback) -> bool {
    if ON_DOUBLE_CLICK.set(on_double_click).is_err() {
        return true;
    }
    install_hook()
}

pub fn watch_drag(on_rect: RectCallback) -> bool {
    if ON_DRAG.set(on_rect).is_err() {
        return true;
    }
    install_hook()
}

pub fn watch_icon_drop(on_drop: IconDropCallback) -> bool {
    if ON_ICON_DROP.set(on_drop).is_err() {
        return true;
    }
    install_hook()
}

pub fn watch_icon_move(on_move: Callback) -> bool {
    if ON_ICON_MOVE.set(on_move).is_err() {
        return true;
    }
    install_hook()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dropped_icon_lands_under_the_mouse_inside_the_view() {
        // Cases de 80 × 100, liste de 1920 × 1080.
        let at = |x, y, index| spot_in(POINT { x, y }, index, (80, 100), (1920, 1080));
        let pos = |x, y| IconPos { x, y };
        assert_eq!(at(500, 300, 0), pos(460, 267));
        // Plusieurs icônes : les suivantes en dessous.
        assert_eq!(at(500, 300, 1), pos(460, 367));
        // Près des bords : gardée dans la liste.
        assert_eq!(at(5, 5, 0), pos(0, 0));
        assert_eq!(at(1919, 1079, 2), pos(1840, 980));
    }

    #[test]
    fn double_click_needs_time_and_distance() {
        let p = |x, y| POINT { x, y };
        assert!(is_double((1000, p(10, 10)), (1300, p(12, 11)), 500, 4, 4));
        assert!(!is_double((1000, p(10, 10)), (1600, p(10, 10)), 500, 4, 4));
        assert!(!is_double((1000, p(10, 10)), (1100, p(30, 10)), 500, 4, 4));
        // Compteur de millisecondes qui repasse par zéro.
        assert!(is_double(
            (u32::MAX - 100, p(0, 0)),
            (100, p(0, 0)),
            500,
            4,
            4
        ));
    }
}
