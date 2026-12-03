//! Positions des icônes du bureau de l'Explorateur, par l'API du Shell (COM).
//!
//! Méthode documentée par Raymond Chen (« Manipulating the positions of desktop
//! icons ») : `IShellWindows::FindWindowSW(SWC_DESKTOP)` donne le navigateur du bureau,
//! puis sa vue active (`IShellView` → `IFolderView`). On y lit, pour chaque icône, son
//! **chemin complet** (nom d'analyse) et sa position, et on la déplace avec
//! `SelectAndPositionItems`. Pas d'injection, pas de lecture de la mémoire de
//! l'Explorateur : l'Explorateur fait lui-même le travail, à notre demande.
//!
//! Chaque appel ouvre sa propre session COM sur le thread courant (mode « appartement »,
//! comme le thread de l'interface) et la referme à la fin ([`ComGuard`]) ; si le thread
//! est déjà initialisé autrement, on s'en accommode.

use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Instant;

use anyhow::{Context, Result};
use tidy_core::geometry::Point;
use tidy_core::icon_stash::{DesktopIcons, IconPos};
use windows::Win32::Foundation::{POINT, S_OK};
use windows::Win32::System::Com::{
    CLSCTX_LOCAL_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    CoUninitialize, IServiceProvider,
};
use windows::Win32::System::Variant::{VARIANT, VT_I4};
use windows::Win32::UI::Shell::Common::{ITEMIDLIST, STRRET};
use windows::Win32::UI::Shell::{
    _SVGIO, CSIDL_DESKTOP, FWF_AUTOARRANGE, FWF_SNAPTOGRID, IEnumIDList, IFolderView, IFolderView2,
    IShellBrowser, IShellFolder, IShellWindows, SHGDN_FORPARSING, SHGetDesktopFolder,
    SID_STopLevelBrowser, SVGIO_ALLVIEW, SVGIO_SELECTION, SVSI_POSITIONITEM, SWC_DESKTOP,
    SWFO_NEEDDISPATCH, ShellWindows, StrRetToStrW,
};
use windows::core::{Interface, PWSTR};

use crate::convert::IconLayout;

/// Icônes du bureau de l'Explorateur.
pub struct ExplorerIcons;

/// Initialise COM sur ce thread (sans erreur s'il l'est déjà, même autrement).
pub(super) fn com_init() {
    // SAFETY: appel sans pointeur ; un thread déjà initialisé renvoie S_FALSE ou
    // RPC_E_CHANGED_MODE, que l'on ignore volontairement.
    let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
}

/// Session COM ouverte sur ce fil le temps d'un appel, refermée à la fin si
/// `CoInitializeEx` l'a acceptée (`S_OK`, ou `S_FALSE` si elle l'était déjà : le
/// compteur de COM est alors simplement rééquilibré). Pour les fils éphémères : sans
/// elle, chacun laisserait une session COM ouverte derrière lui. À déclarer **avant**
/// les objets COM de l'appel, pour qu'elle soit refermée après eux.
#[must_use]
pub(super) struct ComGuard(bool);

impl ComGuard {
    pub(super) fn init() -> Self {
        // SAFETY: appel sans pointeur ; RPC_E_CHANGED_MODE (fil déjà en mode
        // « multithread ») est une erreur : rien à refermer.
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        Self(hr.is_ok())
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: équilibre le CoInitializeEx réussi de `init`, sur le même fil (la
            // garde reste sur la pile de l'appel qui l'a créée).
            unsafe { CoUninitialize() };
        }
    }
}

/// Vue des icônes du bureau. COM doit être initialisé par l'appelant ([`ComGuard`]).
fn folder_view() -> Result<IFolderView> {
    // SAFETY: appels COM documentés, dans l'ordre de la méthode de Raymond Chen ; les
    // VARIANT sont initialisés (VT_I4 pour l'emplacement, vide pour la racine).
    unsafe {
        let windows: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_LOCAL_SERVER)
            .context("fenêtres du Shell inaccessibles")?;
        let mut location = VARIANT::default();
        (*location.Anonymous.Anonymous).vt = VT_I4;
        (*location.Anonymous.Anonymous).Anonymous.lVal = CSIDL_DESKTOP as i32;
        let root = VARIANT::default();
        let mut hwnd = 0i32;
        let dispatch = windows
            .FindWindowSW(&location, &root, SWC_DESKTOP, &mut hwnd, SWFO_NEEDDISPATCH)
            .context("bureau du Shell introuvable")?;
        let provider: IServiceProvider = dispatch.cast()?;
        let browser: IShellBrowser = provider.QueryService(&SID_STopLevelBrowser)?;
        let view = browser.QueryActiveShellView()?;
        Ok(view.cast()?)
    }
}

/// Élément d'identification rendu par le Shell, libéré à la fin.
pub(super) struct Pidl(pub(super) *mut ITEMIDLIST);

impl Drop for Pidl {
    fn drop(&mut self) {
        // SAFETY: pointeur alloué par le Shell (IFolderView::Item), libéré une fois.
        unsafe { CoTaskMemFree(Some(self.0 as *const _)) };
    }
}

/// Chemin complet (nom d'analyse) d'un élément de la vue.
fn parsing_name(folder: &IShellFolder, pidl: &Pidl) -> Result<String> {
    let mut strret = STRRET::default();
    let mut text = PWSTR::null();
    // SAFETY: `pidl` appartient à `folder` (même vue) ; StrRetToStrW alloue `text`,
    // libéré juste après sa copie.
    unsafe {
        folder.GetDisplayNameOf(pidl.0, SHGDN_FORPARSING, &mut strret)?;
        StrRetToStrW(&mut strret, Some(pidl.0), &mut text)?;
        let out = text.to_string();
        CoTaskMemFree(Some(text.0 as *const _));
        Ok(out?)
    }
}

/// Éléments de la vue (`which` : tous ou la sélection), lus par paquets : un
/// aller-retour vers l'Explorateur par paquet, pas un par élément. Chaque appel occupe
/// le fil du bureau de l'Explorateur : moins il y en a, moins le bureau rame.
fn pidls(view: &IFolderView, which: _SVGIO) -> Result<Vec<Pidl>> {
    // SAFETY: énumérateur de la vue obtenue par `folder_view` ; chaque élément rendu par
    // `Next` est alloué pour nous et confié à un `Pidl` qui le libère.
    unsafe {
        let list: IEnumIDList = view.Items(which)?;
        let mut out = Vec::new();
        loop {
            let mut batch = [std::ptr::null_mut(); 128];
            let mut fetched = 0u32;
            let hr = list.Next(&mut batch, Some(&mut fetched));
            let fetched = (fetched as usize).min(batch.len());
            out.extend(batch[..fetched].iter().map(|p| Pidl(*p)));
            hr.ok()?;
            // S_FALSE (moins que demandé) : fin de la liste.
            if hr != S_OK || fetched == 0 {
                break;
            }
        }
        Ok(out)
    }
}

/// Chemins complets des éléments `pidls` : demandés au dossier du bureau **de ce
/// processus** (même espace de noms, sans passer par l'Explorateur), sinon à celui de
/// la vue.
fn paths(view: &IFolderView, pidls: &[Pidl]) -> Result<Vec<PathBuf>> {
    // SAFETY: appels COM sans pointeur à respecter ; COM est initialisé par
    // `folder_view`.
    let local = unsafe { SHGetDesktopFolder() }.ok();
    let mut remote: Option<IShellFolder> = None;
    pidls
        .iter()
        .map(|pidl| {
            if let Some(name) = local.as_ref().and_then(|f| parsing_name(f, pidl).ok()) {
                return Ok(PathBuf::from(name));
            }
            if remote.is_none() {
                // SAFETY: méthode de la vue obtenue par `folder_view`.
                remote = Some(unsafe { view.GetFolder()? });
            }
            let folder = remote.as_ref().context("dossier de la vue")?;
            parsing_name(folder, pidl).map(PathBuf::from)
        })
        .collect()
}

/// Toutes les icônes : (élément, chemin, position). Garde au passage leur disposition
/// pour [`icon_at`].
fn list(view: &IFolderView) -> Result<Vec<(Pidl, PathBuf, IconPos)>> {
    let pidls = pidls(view, SVGIO_ALLVIEW)?;
    let paths = paths(view, &pidls)?;
    let items: Vec<(Pidl, PathBuf, IconPos)> = pidls
        .into_iter()
        .zip(paths)
        .map(|(pidl, path)| {
            // SAFETY: élément de cette vue, gardé en vie par `pidl` pendant l'appel.
            let pos = unsafe { view.GetItemPosition(pidl.0)? };
            Ok((pidl, path, IconPos { x: pos.x, y: pos.y }))
        })
        .collect::<Result<_>>()?;
    let positions = items.iter().map(|(_, _, p)| (p.x, p.y)).collect();
    if let Err(e) = remember_layout(view, positions) {
        log::debug!("espacement des icônes illisible : {e:#}");
    }
    Ok(items)
}

/// Dernière disposition des icônes lue (par [`list`] ou [`icon_at`]) : évite une
/// centaine d'appels COM vers l'Explorateur à chaque appui sur le bureau.
static LAYOUT: Mutex<Option<IconLayout>> = Mutex::new(None);

/// Lit l'espacement des icônes et garde la disposition (`positions` vient d'être lu).
fn remember_layout(view: &IFolderView, positions: Vec<(i32, i32)>) -> Result<IconLayout> {
    let mut spacing = POINT::default();
    // SAFETY: sortie locale ; méthode de la vue de l'appelant.
    unsafe { view.GetSpacing(&mut spacing)? };
    let layout = IconLayout {
        read_at: Instant::now(),
        spacing: (spacing.x, spacing.y),
        positions,
    };
    *LAYOUT.lock().unwrap_or_else(|p| p.into_inner()) = Some(layout.clone());
    Ok(layout)
}

/// Oublie la disposition gardée : une icône vient d'être déplacée.
pub(super) fn forget_layout() {
    *LAYOUT.lock().unwrap_or_else(|p| p.into_inner()) = None;
}

/// Une icône du bureau occupe-t-elle ce point (coordonnées de la liste des icônes) ?
/// Calculé d'après la position et l'espacement des icônes, sans attendre que
/// l'Explorateur ait traité le clic (sa sélection peut arriver tard). D'après la
/// disposition gardée si elle a moins de [`IconLayout::MAX_AGE`], sinon relue.
pub(super) fn icon_at(x: i32, y: i32) -> Result<bool> {
    {
        let layout = LAYOUT.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(layout) = layout.as_ref()
            && layout.fresh(Instant::now())
        {
            return Ok(layout.hit(x, y));
        }
    }
    let _com = ComGuard::init();
    let view = folder_view()?;
    let positions = pidls(&view, SVGIO_ALLVIEW)?
        .iter()
        .map(|pidl| {
            // SAFETY: élément de cette vue, gardé en vie par `pidl` pendant l'appel.
            let pos = unsafe { view.GetItemPosition(pidl.0)? };
            Ok((pos.x, pos.y))
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(remember_layout(&view, positions)?.hit(x, y))
}

/// Chemins complets (noms d'analyse) des icônes sélectionnées sur le bureau.
pub(super) fn selected() -> Result<Vec<PathBuf>> {
    let _com = ComGuard::init();
    let view = folder_view()?;
    // Rien de sélectionné : certaines versions de Windows répondent par une erreur.
    let Ok(pidls) = pidls(&view, SVGIO_SELECTION) else {
        return Ok(Vec::new());
    };
    paths(&view, &pidls)
}

fn same(a: &std::path::Path, b: &std::path::Path) -> bool {
    a.to_string_lossy()
        .eq_ignore_ascii_case(&b.to_string_lossy())
}

impl DesktopIcons for ExplorerIcons {
    fn positions(&self) -> Result<Vec<(PathBuf, IconPos)>> {
        let _com = ComGuard::init();
        let view = folder_view()?;
        Ok(list(&view)?
            .into_iter()
            .map(|(_, path, pos)| (path, pos))
            .collect())
    }

    fn move_icons(&self, moves: &[(PathBuf, IconPos)]) -> Result<()> {
        let _com = ComGuard::init();
        let view = folder_view()?;
        let items = list(&view)?;
        let mut pidls: Vec<*const ITEMIDLIST> = Vec::new();
        let mut points: Vec<POINT> = Vec::new();
        for (path, pos) in moves {
            if let Some((pidl, _, _)) = items.iter().find(|(_, p, _)| same(p, path)) {
                pidls.push(pidl.0 as *const ITEMIDLIST);
                points.push(POINT { x: pos.x, y: pos.y });
            }
        }
        if pidls.is_empty() {
            return Ok(());
        }
        // Les positions lues par `list` ne vaudront plus.
        forget_layout();
        // SAFETY: `pidls` et `points` ont la même longueur et vivent pendant l'appel ;
        // les éléments appartiennent à cette vue (`items` les garde en vie).
        unsafe {
            view.SelectAndPositionItems(
                pidls.len() as u32,
                pidls.as_ptr(),
                Some(points.as_ptr()),
                SVSI_POSITIONITEM.0 as u32,
            )?;
        }
        Ok(())
    }

    fn exists(&self, path: &std::path::Path) -> bool {
        // Élément système (Corbeille, Ce PC…) : toujours là.
        path.to_string_lossy().starts_with("::{") || path.symlink_metadata().is_ok()
    }

    fn auto_arrange(&self) -> Result<bool> {
        let _com = ComGuard::init();
        let view: IFolderView2 = folder_view()?.cast()?;
        // SAFETY: lecture des options de la vue.
        let flags = unsafe { view.GetCurrentFolderFlags()? };
        Ok(flags & FWF_AUTOARRANGE.0 as u32 != 0)
    }

    fn set_auto_arrange(&self, on: bool) -> Result<()> {
        set_flag(FWF_AUTOARRANGE.0 as u32, on)
    }

    fn snap_to_grid(&self) -> Result<bool> {
        let _com = ComGuard::init();
        let view: IFolderView2 = folder_view()?.cast()?;
        // SAFETY: lecture des options de la vue.
        let flags = unsafe { view.GetCurrentFolderFlags()? };
        Ok(flags & FWF_SNAPTOGRID.0 as u32 != 0)
    }

    fn set_snap_to_grid(&self, on: bool) -> Result<()> {
        set_flag(FWF_SNAPTOGRID.0 as u32, on)
    }

    fn spot_at(&self, at: Point, index: usize) -> Option<IconPos> {
        super::desktop::icon_spot(at, index)
    }
}

/// Change une seule option de la vue du bureau.
fn set_flag(bit: u32, on: bool) -> Result<()> {
    let _com = ComGuard::init();
    let view: IFolderView2 = folder_view()?.cast()?;
    // SAFETY: le masque limite le changement au seul bit demandé.
    unsafe { view.SetCurrentFolderFlags(bit, if on { bit } else { 0 })? };
    Ok(())
}
