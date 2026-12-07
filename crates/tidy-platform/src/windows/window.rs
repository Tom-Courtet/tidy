//! Fenêtres posées sur le bureau, sous Windows.
//!
//! Une boîte doit rester **sous toutes les applis** et **survivre à Win+D** (« Afficher
//! le bureau »), comme les boîtes de l'original. Deux réglages, cumulés :
//!
//! 1. **Propriétaire `Progman`** (la fenêtre du bureau) : une fenêtre possédée reste
//!    toujours au-dessus de son propriétaire, et « Afficher le bureau » ne masque pas
//!    les fenêtres possédées par le bureau.
//! 2. **Toujours sous les applis** : une sous-classe de la fenêtre remplace tout
//!    changement d'ordre (clic, activation) par une place juste au-dessus des autres
//!    boîtes, ou `HWND_BOTTOM` s'il n'y en a pas. Avec le propriétaire, la fenêtre se
//!    retrouve au-dessus du bureau ; la boîte cliquée ou dépliée passe devant les
//!    autres.
//!
//! Plus `WS_EX_TOOLWINDOW` : ni barre des tâches, ni Alt+Tab. La sous-classe le remet
//! à chaque changement de style : winit réécrit tout le style étendu dès qu'un de ses
//! propres réglages change (redimensionnable ou non, quand une boîte se plie ou se
//! déplie), et l'effaçait. La boîte apparaissait alors dans Alt+Tab, et les autres
//! boîtes ne la reconnaissaient plus pour passer devant elle.
//!
//! Variante d'essai : `TIDY_WIN_DESKTOP=bottom` n'applique que le point 2 (sans
//! propriétaire), pour comparer sur une machine où le point 1 poserait problème.

use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use tidy_core::geometry::Rect;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumThreadWindows, FindWindowW, GW_HWNDNEXT, GW_HWNDPREV, GWL_EXSTYLE, GWLP_HWNDPARENT,
    GetTopWindow, GetWindow, GetWindowLongPtrW, GetWindowTextW, GetWindowThreadProcessId,
    HWND_BOTTOM, HWND_TOP, HWND_TOPMOST, IsWindowVisible, STYLESTRUCT, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos,
    WINDOWPOS, WM_STYLECHANGING, WM_WINDOWPOSCHANGING, WS_EX_APPWINDOW, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST,
};
use windows_sys::core::BOOL;

use super::{screens, wide};
use crate::SurfaceLevel;

/// Identifiant de notre sous-classe (arbitraire, unique dans ce processus).
const SUBCLASS_ID: usize = 0x7469_6479; // « tidy »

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

fn owner_mode() -> bool {
    std::env::var("TIDY_WIN_DESKTOP").as_deref() != Ok("bottom")
}

/// Sous-classe : toute remontée dans la pile devient « tout en bas », sauf pendant un
/// accès rapide (`raised` ≠ 0, voir [`raise`]). Garde aussi `WS_EX_TOOLWINDOW`.
unsafe extern "system" fn keep_at_bottom(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    raised: usize,
) -> LRESULT {
    if msg == WM_STYLECHANGING && wparam as isize == GWL_EXSTYLE as isize && lparam != 0 {
        // SAFETY: pour WM_STYLECHANGING, `lparam` pointe sur la STYLESTRUCT que le
        // système nous laisse modifier.
        let style = unsafe { &mut *(lparam as *mut STYLESTRUCT) };
        style.styleNew = (style.styleNew | WS_EX_TOOLWINDOW) & !WS_EX_APPWINDOW;
    }
    if msg == WM_WINDOWPOSCHANGING && lparam != 0 && raised == 0 {
        // SAFETY: pour WM_WINDOWPOSCHANGING, `lparam` pointe sur la WINDOWPOS que le
        // système nous laisse modifier.
        let pos = unsafe { &mut *(lparam as *mut WINDOWPOS) };
        if pos.flags & SWP_NOZORDER == 0 {
            match above_other_surfaces(hwnd) {
                Some(after) => pos.hwndInsertAfter = after,
                None => pos.flags |= SWP_NOZORDER,
            }
        }
    }
    // SAFETY: on rend la main à la procédure d'origine, avec les mêmes arguments.
    unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
}

/// Accès rapide : passe la fenêtre au-dessus de toutes les applis et au premier plan
/// (`raised`), ou la remet tout en bas. Le « toujours en bas » est suspendu entre les
/// deux ; le propriétaire `Progman` reste (une fenêtre possédée peut passer au premier
/// plan sans entraîner son propriétaire).
///
/// Attention : [`make_surface`] remet la fenêtre en bas ; ne pas l'appeler pendant un
/// accès rapide.
pub fn raise(hwnd: HWND, raised: bool) {
    // SAFETY: `hwnd` est une fenêtre vivante de ce thread (trouvée par son titre) ; la
    // sous-classe est la même que celle de `make_surface`, seule sa donnée change.
    unsafe {
        SetWindowSubclass(hwnd, Some(keep_at_bottom), SUBCLASS_ID, usize::from(raised));
        if raised {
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
        } else {
            // HWND_BOTTOM retire aussi l'état « au-dessus de tout ».
            SetWindowPos(
                hwnd,
                HWND_BOTTOM,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
    }
}

pub fn make_surface(hwnd: HWND, frame: Rect, level: SurfaceLevel) {
    // SAFETY: `hwnd` est une fenêtre vivante de ce processus (créée par winit).
    unsafe {
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        let ex = (ex | WS_EX_TOOLWINDOW) & !WS_EX_APPWINDOW;
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex as isize);
        if owner_mode() && level == SurfaceLevel::DesktopIcons {
            let desktop = progman();
            if !desktop.is_null() {
                SetWindowLongPtrW(hwnd, GWLP_HWNDPARENT, desktop as isize);
            }
        }
        // Une seule sous-classe par fenêtre : SetWindowSubclass remplace la nôtre si
        // elle existe déjà (même identifiant).
        SetWindowSubclass(hwnd, Some(keep_at_bottom), SUBCLASS_ID, 0);
        let (x, y, w, h) = screens::to_physical(frame);
        SetWindowPos(
            hwnd,
            HWND_BOTTOM,
            x,
            y,
            w,
            h,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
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
