//! Redimensionnement par pas (colonnes et lignes d'une boîte) : une sous-classe de la
//! fenêtre corrige le rectangle que propose le système pendant qu'on tire un bord
//! (`WM_SIZING`), avant qu'il ne s'applique. La boîte grandit ainsi d'une colonne ou
//! d'une ligne entière à la fois, sans à-coup.

use std::sync::Mutex;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows_sys::Win32::UI::WindowsAndMessaging::{WM_NCDESTROY, WM_SIZING};

use super::window;
use crate::ResizeStep;
use crate::convert::snap_sizing;

/// Identifiant de cette sous-classe (distinct de celle qui garde la fenêtre en bas).
const SUBCLASS_ID: usize = 0x7469_7073; // « tips »

/// Pas de chaque fenêtre, par poignée.
static STEPS: Mutex<Vec<(usize, ResizeStep)>> = Mutex::new(Vec::new());

fn step_of(hwnd: HWND) -> Option<ResizeStep> {
    let steps = STEPS.lock().unwrap_or_else(|p| p.into_inner());
    steps
        .iter()
        .find(|(h, _)| *h == hwnd as usize)
        .map(|(_, step)| *step)
}

/// Pas de la fenêtre `title` (`None` : libre). `false` si elle n'existe pas encore.
pub fn set_step(title: &str, step: Option<ResizeStep>) -> bool {
    let Some(hwnd) = window::find_titled(title) else {
        return false;
    };
    {
        let mut steps = STEPS.lock().unwrap_or_else(|p| p.into_inner());
        steps.retain(|(h, _)| *h != hwnd as usize);
        if let Some(step) = step {
            steps.push((hwnd as usize, step));
        }
    }
    // SAFETY: fenêtre de ce thread (trouvée parmi celles de winit) ; la procédure vit
    // autant que le programme. Même identifiant : la sous-classe est remplacée, pas
    // doublée.
    unsafe { SetWindowSubclass(hwnd, Some(snap_on_sizing), SUBCLASS_ID, 0) != 0 }
}

unsafe extern "system" fn snap_on_sizing(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    if msg == WM_SIZING
        && lparam != 0
        && let Some(step) = step_of(hwnd)
    {
        // SAFETY: fenêtre reçue du système.
        let dpi = unsafe { GetDpiForWindow(hwnd) };
        let scale = if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 };
        // SAFETY: pour WM_SIZING, `lparam` pointe sur le rectangle proposé, à modifier
        // sur place.
        let rect = unsafe { &mut *(lparam as *mut RECT) };
        let edges = [rect.left, rect.top, rect.right, rect.bottom];
        let snapped = snap_sizing(edges, wparam as u32, &step, scale);
        [rect.left, rect.top, rect.right, rect.bottom] = snapped;
    }
    if msg == WM_NCDESTROY {
        // Fenêtre détruite : son pas est oublié (une autre fenêtre peut recevoir la même
        // poignée) et la sous-classe retirée, comme le demande la documentation.
        STEPS
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .retain(|(h, _)| *h != hwnd as usize);
        // SAFETY: retire notre propre sous-classe de cette fenêtre, sur son thread.
        unsafe { RemoveWindowSubclass(hwnd, Some(snap_on_sizing), SUBCLASS_ID) };
    }
    // SAFETY: on passe le relais à la procédure suivante, avec les mêmes arguments.
    unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
}
