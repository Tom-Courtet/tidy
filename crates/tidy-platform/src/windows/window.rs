//! Fenêtres posées sur le bureau, sous Windows.
//!
//! Une boîte doit rester **sous toutes les applis** et **survivre à Win+D** (« Afficher
//! le bureau »), comme les boîtes de l'original. Par défaut, sans propriétaire :
//!
//! 1. **Toujours sous les applis** : une sous-classe de la fenêtre remplace tout
//!    changement d'ordre (clic, activation) par une place juste au-dessus des autres
//!    boîtes (la boîte cliquée ou dépliée passe devant elles), ou `HWND_BOTTOM` s'il
//!    n'y en a pas. Pour redescendre tout en bas, [`put_at_bottom`] force `HWND_BOTTOM`.
//! 2. **Juste au-dessus du bureau quand il est au premier plan** : un crochet
//!    d'événements (`SetWinEventHook(EVENT_SYSTEM_FOREGROUND)`, sur le fil de
//!    l'interface) suit la fenêtre au premier plan. Quand c'est le bureau de
//!    l'Explorateur (`WorkerW` ou `Progman`, après Win+D ou un clic sur le fond), les
//!    boîtes passent juste au-dessus de lui (état [`OVER_DESKTOP`], la sous-classe les
//!    y maintient) ; dès qu'une autre appli passe au premier plan, elles retournent tout
//!    en bas.
//!
//! Plus `WS_EX_TOOLWINDOW` : ni barre des tâches, ni Alt+Tab. La sous-classe le remet
//! à chaque changement de style : winit réécrit tout le style étendu dès qu'un de ses
//! propres réglages change (redimensionnable ou non, quand une boîte se plie ou se
//! déplie), et l'effaçait. La boîte apparaissait alors dans Alt+Tab, et les autres
//! boîtes ne la reconnaissaient plus pour passer devant elle.
//!
//! Pourquoi pas de propriétaire `Progman` (l'ancien réglage) : une relation
//! propriétaire entre deux processus **attache leurs files d'entrée**. Si l'Explorateur
//! ou Tidy traîne, les clics de l'autre restent coincés : souris qui bouge, aucun clic
//! qui passe, même sur la barre des tâches. L'ancien réglage reste disponible pour
//! comparer : `TIDY_WIN_DESKTOP=owner` (une fenêtre possédée par le bureau reste
//! au-dessus de lui et « Afficher le bureau » ne la masque pas ; le crochet n'est alors
//! pas installé).

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use tidy_core::geometry::Rect;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::Threading::{GetCurrentProcessId, GetCurrentThreadId};
use windows_sys::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook};
use windows_sys::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EVENT_SYSTEM_FOREGROUND, EnumThreadWindows, FindWindowW, GW_HWNDNEXT, GW_HWNDPREV, GWL_EXSTYLE,
    GWLP_HWNDPARENT, GetForegroundWindow, GetTopWindow, GetWindow, GetWindowLongPtrW,
    GetWindowTextW, GetWindowThreadProcessId, HWND_BOTTOM, HWND_TOP, HWND_TOPMOST, IsWindow,
    IsWindowVisible, STYLESTRUCT, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
    SWP_SHOWWINDOW, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, WINDOWPOS,
    WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WM_NCDESTROY, WM_STYLECHANGING,
    WM_WINDOWPOSCHANGING, WS_EX_APPWINDOW, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
};
use windows_sys::core::BOOL;

use super::{desktop, screens, wide};
use crate::SurfaceLevel;

/// Identifiant de notre sous-classe (arbitraire, unique dans ce processus).
const SUBCLASS_ID: usize = 0x7469_6479; // « tidy »

/// États d'une surface, portés par la donnée de sa sous-classe : tout en bas…
const AT_BOTTOM: usize = 0;
/// … au-dessus de tout, pendant un accès rapide ([`raise`]) …
const RAISED: usize = 1;
/// … ou juste au-dessus du bureau, quand il est au premier plan.
const OVER_DESKTOP: usize = 2;

/// Surfaces posées sur le bureau (poignées), suivies par le crochet du premier plan.
/// Ajoutées par [`make_surface`], retirées à la destruction de la fenêtre.
static SURFACES: Mutex<Vec<usize>> = Mutex::new(Vec::new());
/// État de notre sous-classe par fenêtre (`AT_BOTTOM`, `RAISED`, `OVER_DESKTOP`).
static STATES: Mutex<std::collections::BTreeMap<usize, usize>> =
    Mutex::new(std::collections::BTreeMap::new());

thread_local! {
    /// [`put_at_bottom`] en cours : la sous-classe laisse passer `HWND_BOTTOM` au lieu de
    /// placer la fenêtre au-dessus des autres boîtes.
    static FORCE_BOTTOM: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// [`lift_over_desktop`] en cours : la sous-classe place la fenêtre juste au-dessus
    /// du bureau, et non au-dessus des autres boîtes (qui sont peut-être encore en bas).
    static LIFTING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Fenêtre du bureau de l'Explorateur si c'est la dernière fenêtre d'un autre processus
/// passée au premier plan, 0 sinon.
static DESKTOP: AtomicUsize = AtomicUsize::new(0);

pub fn hwnd(window: &dyn HasWindowHandle) -> Option<HWND> {
    match window.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(h) => Some(h.hwnd.get() as HWND),
        _ => None,
    }
}

/// Fenêtre de ce thread qui porte ce titre.
pub fn find_titled(title: &str) -> Option<HWND> {
    unsafe extern "system" fn collect(hwnd: HWND, data: LPARAM) -> BOOL {
        // SAFETY: `data` est le `&mut Vec` passé à EnumThreadWindows ci-dessous.
        let list = unsafe { &mut *(data as *mut Vec<HWND>) };
        list.push(hwnd);
        1
    }
    let mut windows: Vec<HWND> = Vec::new();
    // SAFETY: les fenêtres de winit vivent sur ce thread ; le rappel ne vit que pendant
    // l'appel, comme `windows`.
    unsafe {
        EnumThreadWindows(
            GetCurrentThreadId(),
            Some(collect),
            &mut windows as *mut Vec<HWND> as LPARAM,
        )
    };
    let wanted: Vec<u16> = title.encode_utf16().collect();
    // Seulement une fenêtre visible : une fenêtre fermée peut rester un instant.
    windows.into_iter().find(|&hwnd| {
        // SAFETY: simple lecture d'état d'une fenêtre de ce thread.
        if unsafe { IsWindowVisible(hwnd) } == 0 {
            return false;
        }
        let mut buf = [0u16; 256];
        // SAFETY: tampon local de 256 caractères, taille passée à l'API.
        let n = unsafe { GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
        n > 0 && buf[..n as usize] == wanted[..]
    })
}

/// Fenêtre du bureau (`Progman`).
fn progman() -> HWND {
    let class = wide("Progman");
    // SAFETY: nom de classe terminé par un zéro.
    unsafe { FindWindowW(class.as_ptr(), std::ptr::null()) }
}

/// Ancien réglage, propriétaire `Progman` (`TIDY_WIN_DESKTOP=owner`) ?
fn owner_mode() -> bool {
    static OWNER: OnceLock<bool> = OnceLock::new();
    *OWNER.get_or_init(|| std::env::var("TIDY_WIN_DESKTOP").as_deref() == Ok("owner"))
}

/// Fenêtre d'un autre processus ? (Lecture sans message : jamais bloquante.)
fn foreign(hwnd: HWND) -> bool {
    let mut pid = 0u32;
    // SAFETY: lecture d'une fenêtre quelconque ; sortie locale (0 si elle a disparu).
    unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
    // SAFETY: fonction sans argument.
    pid != 0 && pid != unsafe { GetCurrentProcessId() }
}

/// Fenêtre du bureau de l'Explorateur (celle qui passe au premier plan après Win+D ou
/// un clic sur le fond) ?
fn is_desktop_window(hwnd: HWND) -> bool {
    !hwnd.is_null() && matches!(desktop::class_of(hwnd).as_str(), "WorkerW" | "Progman")
}

/// Où insérer une surface pour qu'elle soit juste au-dessus de la fenêtre du bureau
/// [`DESKTOP`] : sous la première fenêtre d'un autre processus qui la surmonte, ou tout
/// en haut si aucune ne la surmonte (Win+D) ou si c'est une fenêtre « au-dessus de
/// tout » (barre des tâches). `HWND_BOTTOM` si le bureau n'est plus au premier plan.
/// Lectures seules, sans message : appelable depuis une procédure de fenêtre.
fn above_desktop() -> HWND {
    let desktop = DESKTOP.load(Ordering::Relaxed) as HWND;
    // SAFETY: simple vérification d'une poignée quelconque.
    if desktop.is_null() || unsafe { IsWindow(desktop) } == 0 {
        return HWND_BOTTOM;
    }
    // SAFETY: lecture de l'ordre des fenêtres (nulle en haut de la pile).
    let mut above = unsafe { GetWindow(desktop, GW_HWNDPREV) };
    // Nos propres surfaces sont sautées (borne de sécurité si la pile change en route).
    for _ in 0..1024 {
        if above.is_null() || foreign(above) {
            break;
        }
        // SAFETY: idem.
        above = unsafe { GetWindow(above, GW_HWNDPREV) };
    }
    if above.is_null() || !foreign(above) {
        return HWND_TOP;
    }
    // SAFETY: lecture du style d'une fenêtre existante (0 si elle a disparu).
    let ex = unsafe { GetWindowLongPtrW(above, GWL_EXSTYLE) } as u32;
    if ex & WS_EX_TOPMOST != 0 {
        HWND_TOP
    } else {
        above
    }
}

/// Sous-classe : toute remontée dans la pile devient « tout en bas » ([`AT_BOTTOM`]) ou
/// « juste au-dessus du bureau » ([`OVER_DESKTOP`]) ; libre pendant un accès rapide
/// ([`RAISED`], voir [`raise`]). Garde aussi `WS_EX_TOOLWINDOW`. Retirée à la
/// destruction de la fenêtre.
unsafe extern "system" fn keep_at_bottom(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    state: usize,
) -> LRESULT {
    if msg == WM_STYLECHANGING && wparam as isize == GWL_EXSTYLE as isize && lparam != 0 {
        // SAFETY: pour WM_STYLECHANGING, `lparam` pointe sur la STYLESTRUCT que le
        // système nous laisse modifier.
        let style = unsafe { &mut *(lparam as *mut STYLESTRUCT) };
        style.styleNew = (style.styleNew | WS_EX_TOOLWINDOW) & !WS_EX_APPWINDOW;
    }
    if msg == WM_WINDOWPOSCHANGING && lparam != 0 && state != RAISED {
        // SAFETY: pour WM_WINDOWPOSCHANGING, `lparam` pointe sur la WINDOWPOS que le
        // système nous laisse modifier.
        let pos = unsafe { &mut *(lparam as *mut WINDOWPOS) };
        if pos.flags & SWP_NOZORDER == 0 {
            if state == OVER_DESKTOP {
                if LIFTING.get() {
                    pos.hwndInsertAfter = above_desktop();
                } else {
                    // Clic ou dépliage : devant les autres boîtes, toujours au-dessus du
                    // bureau.
                    match above_other_surfaces(hwnd) {
                        Some(after) if after == HWND_BOTTOM => {
                            pos.hwndInsertAfter = above_desktop()
                        }
                        Some(after) => pos.hwndInsertAfter = after,
                        None => pos.flags |= SWP_NOZORDER,
                    }
                }
            } else if FORCE_BOTTOM.get() {
                pos.hwndInsertAfter = HWND_BOTTOM;
            } else {
                match above_other_surfaces(hwnd) {
                    Some(after) => pos.hwndInsertAfter = after,
                    None => pos.flags |= SWP_NOZORDER,
                }
            }
        }
    }
    if msg == WM_NCDESTROY {
        forget_surface(hwnd);
        // SAFETY: retire notre propre sous-classe de cette fenêtre, sur son thread,
        // comme le demande la documentation (au plus tard à WM_NCDESTROY).
        unsafe { RemoveWindowSubclass(hwnd, Some(keep_at_bottom), SUBCLASS_ID) };
    }
    // SAFETY: on rend la main à la procédure d'origine, avec les mêmes arguments.
    unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
}

/// Pose (ou remplace : même identifiant) la sous-classe avec cet état.
fn set_state(hwnd: HWND, state: usize) {
    // SAFETY: fenêtre de ce thread ; la procédure vit autant que le programme. Une
    // seule sous-classe par fenêtre : SetWindowSubclass remplace la nôtre si elle
    // existe déjà, seule sa donnée change.
    if unsafe { SetWindowSubclass(hwnd, Some(keep_at_bottom), SUBCLASS_ID, state) } != 0 {
        STATES
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(hwnd as usize, state);
    }
}

/// État de la surface, `None` sans notre sous-classe. Tenu ici plutôt que relu par
/// `GetWindowSubclass` : la version de base de `comctl32.dll` (sans manifeste) ne
/// l'exporte que par numéro, et Windows refuserait de lancer l'exe.
fn state_of(hwnd: HWND) -> Option<usize> {
    STATES
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(&(hwnd as usize))
        .copied()
}

fn remember_surface(hwnd: HWND) {
    let mut surfaces = SURFACES.lock().unwrap_or_else(|p| p.into_inner());
    if !surfaces.contains(&(hwnd as usize)) {
        surfaces.push(hwnd as usize);
    }
}

fn forget_surface(hwnd: HWND) {
    STATES
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .remove(&(hwnd as usize));
    SURFACES
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .retain(|&h| h != hwnd as usize);
}

fn is_surface(hwnd: HWND) -> bool {
    SURFACES
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .contains(&(hwnd as usize))
}

/// Copie de la liste : le verrou est rendu avant de toucher aux fenêtres (qui reçoivent
/// alors des messages, sur ce même fil).
fn surfaces() -> Vec<HWND> {
    SURFACES
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .iter()
        .map(|&h| h as HWND)
        .collect()
}

/// Surfaces, de la plus haute à la plus basse dans la pile des fenêtres. Pour les
/// déplacer toutes sans changer leur ordre (la dernière boîte cliquée reste devant).
fn surfaces_top_down() -> Vec<HWND> {
    let mut list = surfaces();
    let mut rank = std::collections::HashMap::new();
    // SAFETY: lectures de l'ordre des fenêtres, sans message envoyé.
    let mut w = unsafe { GetTopWindow(std::ptr::null_mut()) };
    // Borne de sécurité si la pile change en route.
    for i in 0..100_000usize {
        if w.is_null() {
            break;
        }
        if list.contains(&w) {
            rank.insert(w as usize, i);
        }
        // SAFETY: idem.
        w = unsafe { GetWindow(w, GW_HWNDNEXT) };
    }
    list.sort_by_key(|h| rank.get(&(*h as usize)).copied().unwrap_or(usize::MAX));
    list
}

/// Passe la surface juste au-dessus du bureau, et l'y maintient.
fn lift_over_desktop(hwnd: HWND) {
    set_state(hwnd, OVER_DESKTOP);
    LIFTING.set(true);
    // SAFETY: fenêtre de ce thread ; la sous-classe corrige la place demandée.
    unsafe {
        SetWindowPos(
            hwnd,
            above_desktop(),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        )
    };
    LIFTING.set(false);
}

/// Remet la surface tout en bas, et l'y maintient.
fn put_at_bottom(hwnd: HWND) {
    set_state(hwnd, AT_BOTTOM);
    FORCE_BOTTOM.set(true);
    // SAFETY: fenêtre de ce thread. HWND_BOTTOM retire aussi l'état « au-dessus de
    // tout ».
    unsafe {
        SetWindowPos(
            hwnd,
            HWND_BOTTOM,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        )
    };
    FORCE_BOTTOM.set(false);
}

/// Place une surface hors accès rapide : au-dessus du bureau s'il est au premier
/// plan (et sans propriétaire), sinon tout en bas.
fn settle(hwnd: HWND) {
    if !owner_mode() && DESKTOP.load(Ordering::Relaxed) != 0 && is_surface(hwnd) {
        lift_over_desktop(hwnd);
    } else {
        put_at_bottom(hwnd);
    }
}

/// Crochet du premier plan (fenêtres des autres processus seulement). Appelé sur le fil
/// qui l'a installé (celui de l'interface), pendant qu'il pompe ses messages. Rien ici
/// ne peut paniquer : verrous empoisonnés acceptés, aucune indexation.
unsafe extern "system" fn on_foreground(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    _object: i32,
    _child: i32,
    _thread: u32,
    _time: u32,
) {
    if event != EVENT_SYSTEM_FOREGROUND || hwnd.is_null() || !foreign(hwnd) {
        return;
    }
    let desktop = is_desktop_window(hwnd);
    DESKTOP.store(if desktop { hwnd as usize } else { 0 }, Ordering::Relaxed);
    // Accès rapide (ou fenêtre sans notre sous-classe) : on n'y touche pas. Ordre des
    // boîtes gardé : de la plus basse à la plus haute pour les monter (chacune passe
    // au-dessus des précédentes), de la plus haute à la plus basse pour les descendre.
    let surfaces = surfaces_top_down();
    if desktop {
        for &surface in surfaces.iter().rev() {
            if matches!(state_of(surface), Some(AT_BOTTOM | OVER_DESKTOP)) {
                lift_over_desktop(surface);
            }
        }
    } else {
        for surface in surfaces {
            if state_of(surface) == Some(OVER_DESKTOP) {
                put_at_bottom(surface);
            }
        }
    }
}

/// Installe le crochet du premier plan, une fois par processus, sur ce fil (celui de
/// l'interface, qui pompe ses messages : condition de `WINEVENT_OUTOFCONTEXT`).
fn watch_foreground() {
    static TRIED: AtomicBool = AtomicBool::new(false);
    if TRIED.swap(true, Ordering::SeqCst) {
        return;
    }
    // État de départ : le bureau est peut-être déjà au premier plan.
    // SAFETY: fonction sans argument.
    let fg = unsafe { GetForegroundWindow() };
    if is_desktop_window(fg) && foreign(fg) {
        DESKTOP.store(fg as usize, Ordering::Relaxed);
    }
    // SAFETY: crochet hors contexte (aucune DLL injectée), procédure de cet exécutable,
    // qui vit autant que le programme ; retiré par Windows à la fin du processus.
    let hook = unsafe {
        SetWinEventHook(
            EVENT_SYSTEM_FOREGROUND,
            EVENT_SYSTEM_FOREGROUND,
            std::ptr::null_mut(),
            Some(on_foreground),
            0,
            0,
            WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
        )
    };
    if hook.is_null() {
        log::warn!("crochet du premier plan refusé : les boîtes ne survivront pas à Win+D");
    }
}

/// Accès rapide : passe la fenêtre au-dessus de toutes les applis et au premier plan
/// (`raised`), ou la remet à sa place (tout en bas, ou au-dessus du bureau s'il est au
/// premier plan). Le maintien en bas est suspendu entre les deux.
///
/// Attention : [`make_surface`] remet la fenêtre à sa place ; ne pas l'appeler pendant
/// un accès rapide.
pub fn raise(hwnd: HWND, raised: bool) {
    if !raised {
        settle(hwnd);
        return;
    }
    set_state(hwnd, RAISED);
    // SAFETY: `hwnd` est une fenêtre vivante de ce thread (trouvée par son titre).
    unsafe {
        SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW,
        );
        // Peut être refusé si l'utilisateur travaille dans une autre appli : la
        // fenêtre reste alors visible au-dessus, sans le clavier.
        SetForegroundWindow(hwnd);
    }
}

pub fn make_surface(hwnd: HWND, frame: Rect, level: SurfaceLevel) {
    let on_desktop = level == SurfaceLevel::DesktopIcons;
    // SAFETY: `hwnd` est une fenêtre vivante de ce processus (créée par winit).
    unsafe {
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        let ex = (ex | WS_EX_TOOLWINDOW) & !WS_EX_APPWINDOW;
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex as isize);
        if owner_mode() && on_desktop {
            let desktop = progman();
            if !desktop.is_null() {
                SetWindowLongPtrW(hwnd, GWLP_HWNDPARENT, desktop as isize);
            }
        }
    }
    set_state(hwnd, AT_BOTTOM);
    let (x, y, w, h) = screens::to_physical(frame);
    // SAFETY: fenêtre vivante de ce processus.
    unsafe {
        SetWindowPos(
            hwnd,
            HWND_BOTTOM,
            x,
            y,
            w,
            h,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        )
    };
    if on_desktop && !owner_mode() {
        remember_surface(hwnd);
        watch_foreground();
        // Bureau déjà au premier plan (après Win+D) : la boîte se montre aussitôt.
        settle(hwnd);
    }
}

/// Où insérer `hwnd` pour qu'elle passe juste au-dessus de la plus haute des autres
/// fenêtres de Tidy posées sur le bureau (boîtes, widgets), donc devant elles mais
/// toujours sous les applications : `HWND_BOTTOM` s'il n'y en a aucune, `None` si
/// `hwnd` est déjà la plus haute (et pas « au-dessus de tout »). Lectures seules, sans message : appelable depuis la
/// procédure de la fenêtre.
fn above_other_surfaces(hwnd: HWND) -> Option<HWND> {
    // SAFETY: lectures de l'ordre et du style des fenêtres, sans message envoyé.
    unsafe {
        let thread = GetWindowThreadProcessId(hwnd, std::ptr::null_mut());
        // « Au-dessus de tout » (accès rapide qui finit) : elle doit redescendre, même
        // si elle est en tête de la pile.
        let topmost = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST != 0;
        let mut w = GetTopWindow(std::ptr::null_mut());
        while !w.is_null() {
            if w == hwnd {
                if !topmost {
                    return None;
                }
                w = GetWindow(w, GW_HWNDNEXT);
                continue;
            }
            let ex = GetWindowLongPtrW(w, GWL_EXSTYLE) as u32;
            if GetWindowThreadProcessId(w, std::ptr::null_mut()) == thread
                && IsWindowVisible(w) != 0
                && ex & WS_EX_TOPMOST == 0
                && ex & WS_EX_TOOLWINDOW != 0
            {
                // SetWindowPos place la fenêtre *sous* `hwndInsertAfter` : on vise celle
                // qui surmonte cette boîte.
                let above = GetWindow(w, GW_HWNDPREV);
                return Some(if above.is_null() { HWND_TOP } else { above });
            }
            w = GetWindow(w, GW_HWNDNEXT);
        }
        Some(HWND_BOTTOM)
    }
}

/// Boîte qu'on déplie ou qu'on clique : devant les autres boîtes (la sous-classe
/// choisit la place, voir [`above_other_surfaces`]), sans l'activer.
pub fn bring_forward(hwnd: HWND) {
    // SAFETY: `hwnd` est une fenêtre vivante de ce thread (trouvée par son titre).
    unsafe {
        SetWindowPos(
            hwnd,
            HWND_TOP,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
    }
}
