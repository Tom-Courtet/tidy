//! Icônes rangées dans une boîte : masquées du bureau du système en les déplaçant hors
//! de l'écran (Windows, piste 1 ; logique dans `tidy_core::icon_stash`).

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::Result;
use tidy_core::geometry::Point;
use tidy_core::icon_stash::{self, DesktopIcons, IconPos, IconStash, SyncReport};
use tidy_core::settings::{DesktopMode, Settings};
use tidy_core::store::{desktop_dirs, resolve_desktop_item};
use tidy_core::system_items::{self, SystemItem, from_explorer};
use tidy_core::{DesktopState, Store};

/// Icônes du bureau du système, les éléments système nommés comme dans les boîtes
/// (`::{CLSID}`) : l'Explorateur peut les nommer autrement (autre CLSID du même
/// élément, dossier de l'utilisateur sous son chemin). Le journal des positions garde
/// ainsi le nom des boîtes.
struct Named {
    inner: &'static dyn DesktopIcons,
    /// Nom dans les boîtes (en minuscules) → nom de l'Explorateur, noté à chaque
    /// lecture des positions.
    explorer: RefCell<HashMap<String, PathBuf>>,
    /// Noms `::{…}` de l'Explorateur qui ne correspondent à aucun élément connu (pour
    /// le journal).
    unknown: RefCell<Vec<String>>,
}

impl Named {
    fn current() -> Option<Self> {
        Some(Self {
            inner: tidy_platform::current().desktop_icon_positions()?,
            explorer: RefCell::default(),
            unknown: RefCell::default(),
        })
    }

    /// Nom dans les boîtes d'une icône que l'Explorateur nomme `path`.
    fn tidy_name(&self, path: PathBuf) -> PathBuf {
        let text = path.to_string_lossy().into_owned();
        match from_explorer(&text).or_else(|| user_folder(&text)) {
            Some(item) => {
                self.explorer
                    .borrow_mut()
                    .insert(item.id.to_ascii_lowercase(), path);
                PathBuf::from(item.id)
            }
            None => {
                if system_items::is_system(&text) {
                    self.unknown.borrow_mut().push(text);
                }
                path
            }
        }
    }

    /// Nom de l'Explorateur d'une icône nommée `path` dans les boîtes.
    fn explorer_name(&self, path: &Path) -> PathBuf {
        let key = path.to_string_lossy().to_ascii_lowercase();
        self.explorer
            .borrow()
            .get(&key)
            .cloned()
            .unwrap_or_else(|| path.to_path_buf())
    }
}

/// Le dossier de l'utilisateur, que l'Explorateur nomme par son chemin.
fn user_folder(name: &str) -> Option<SystemItem> {
    if !cfg!(windows) {
        return None;
    }
    let home = std::env::var_os("USERPROFILE")?;
    if !home.to_string_lossy().eq_ignore_ascii_case(name) {
        return None;
    }
    system_items::ALL
        .into_iter()
        .find(|i| i.label_key == "system_items.user_folder")
}

impl DesktopIcons for Named {
    fn positions(&self) -> Result<Vec<(PathBuf, IconPos)>> {
        self.explorer.borrow_mut().clear();
        self.unknown.borrow_mut().clear();
        Ok(self
            .inner
            .positions()?
            .into_iter()
            .map(|(path, pos)| (self.tidy_name(path), pos))
            .collect())
    }

    fn move_icons(&self, moves: &[(PathBuf, IconPos)]) -> Result<()> {
        let moves: Vec<(PathBuf, IconPos)> = moves
            .iter()
            .map(|(path, pos)| (self.explorer_name(path), *pos))
            .collect();
        self.inner.move_icons(&moves)
    }

    fn auto_arrange(&self) -> Result<bool> {
        self.inner.auto_arrange()
    }

    fn set_auto_arrange(&self, on: bool) -> Result<()> {
        self.inner.set_auto_arrange(on)
    }

    fn snap_to_grid(&self) -> Result<bool> {
        self.inner.snap_to_grid()
    }

    fn set_snap_to_grid(&self, on: bool) -> Result<()> {
        self.inner.set_snap_to_grid(on)
    }

    fn spot_at(&self, at: Point, index: usize) -> Option<IconPos> {
        self.inner.spot_at(at, index)
    }

    fn exists(&self, path: &Path) -> bool {
        self.inner.exists(path)
    }
}

/// Noms (tels que dans les boîtes) des éléments rangés dans une boîte.
pub fn boxed_names(state: &DesktopState) -> Vec<String> {
    state
        .boxes
        .iter()
        .flat_map(|b| b.items())
        .map(|item| item.0.clone())
        .collect()
}

/// Chemins des éléments nommés `names` dans les boîtes (bureau de l'utilisateur ou
/// bureau public).
pub fn paths_of(names: &[String]) -> Vec<PathBuf> {
    let dirs = desktop_dirs();
    names
        .iter()
        .filter_map(|name| item_path(&dirs, name))
        .collect()
}

/// Chemins des éléments rangés dans une boîte d'après les fichiers enregistrés, lus
/// strictement : un fichier illisible un instant (antivirus, synchronisation OneDrive)
/// lu comme vide rendrait au bureau toutes les icônes rangées.
fn stored_boxed_paths(store: &Store) -> Result<Vec<PathBuf>> {
    let settings: Settings = store.try_load()?;
    // Boîtes désactivées : rien ne les montre, les icônes rangées restent donc sur le
    // bureau du système (sinon les fichiers seraient invisibles).
    if settings.effective_desktop_mode() == DesktopMode::Off {
        return Ok(Vec::new());
    }
    let state: DesktopState = store.try_load()?;
    Ok(paths_of(&boxed_names(&state)))
}

/// Chemin d'un élément rangé sous le nom `name`.
fn item_path(dirs: &[PathBuf], name: &str) -> Option<PathBuf> {
    // Élément système (Corbeille…) : nommé `::{CLSID}` (voir `Named`).
    if system_items::is_system(name) {
        Some(PathBuf::from(name))
    } else {
        resolve_desktop_item(dirs, name)
    }
}

/// Au-delà, une synchronisation est notée comme lente dans le journal (l'Explorateur
/// répond lentement : le bureau rame pendant ce temps).
const SLOW_SYNC: std::time::Duration = std::time::Duration::from_millis(400);

/// Masque les icônes rangées (d'après les fichiers enregistrés) et rend les autres.
/// `None` : pas disponible sur cet OS. Réglages ou état du bureau illisibles : erreur,
/// rien ne bouge.
pub fn sync(store: &Store, extra: &[PathBuf]) -> Option<Result<SyncReport>> {
    // Pas d'icônes à déplacer sur cet OS : ne rien lire.
    tidy_platform::current().desktop_icon_positions()?;
    let mut boxed = match stored_boxed_paths(store) {
        Ok(boxed) => boxed,
        Err(e) => return Some(Err(e.context("icônes rangées laissées telles quelles"))),
    };
    boxed.extend_from_slice(extra);
    sync_paths(store, &boxed, true)
}

/// Masque les icônes de `boxed` (éléments rangés, calculés par l'appelant) et rend les
/// autres. `verbose` : noter les éléments système introuvables.
pub fn sync_paths(store: &Store, boxed: &[PathBuf], verbose: bool) -> Option<Result<SyncReport>> {
    let icons = Named::current()?;
    let started = std::time::Instant::now();
    let report = icon_stash::sync(store, &icons, boxed);
    let took = started.elapsed();
    if took >= SLOW_SYNC {
        log::warn!(
            "icônes rangées : l'Explorateur a mis {} ms à répondre ({} icônes sur le bureau)",
            took.as_millis(),
            report.as_ref().map_or(0, |r| r.on_desktop)
        );
    }
    // Élément système rangé que l'Explorateur ne montre pas sous un nom connu : noter
    // ceux qu'il montre, pour comprendre.
    let system_missing = matches!(&report, Ok(r) if has_system(&r.not_found));
    if verbose && system_missing {
        log::info!(
            "éléments système vus sur le bureau de l'Explorateur sans correspondance : {:?}",
            icons.unknown.borrow()
        );
    }
    Some(report)
}

/// Un des chemins désigne-t-il un élément système ?
fn has_system(paths: &[PathBuf]) -> bool {
    paths
        .iter()
        .any(|p| system_items::is_system(&p.to_string_lossy()))
}

/// Vérification régulière : l'Explorateur remet parfois à l'écran des icônes masquées
/// (actualisation du bureau, nouvel élément, changement d'écran). Rien n'est lu chez
/// l'Explorateur si rien n'est rangé ni masqué. `boxed` : comme pour [`sync_paths`].
pub fn check_paths(store: &Store, boxed: &[PathBuf]) -> Option<Result<SyncReport>> {
    // Pas d'icônes à déplacer sur cet OS : ne rien relire.
    tidy_platform::current().desktop_icon_positions()?;
    let nothing_hidden = store
        .try_load::<IconStash>()
        .is_ok_and(|s| s.original.is_empty());
    if nothing_hidden && boxed.is_empty() {
        return None;
    }
    sync_paths(store, boxed, false)
}

/// Note ce qu'a fait [`check`], seulement s'il a dû remasquer ou rendre des icônes (la
/// vérification revient toutes les quelques secondes).
pub fn log_check(result: Option<Result<SyncReport>>) {
    match result {
        Some(Ok(r)) if r.hidden + r.restored > 0 => {
            log::info!(
                "icônes revenues à l'écran : {} remasquées, {} rendues",
                r.hidden,
                r.restored
            );
        }
        Some(Err(e)) => log::debug!("vérification des icônes rangées : {e:#}"),
        _ => {}
    }
}

/// Note ce qu'a fait [`sync`] dans le journal ; `quiet` : rien si rien n'a changé.
pub fn log_report(result: Option<Result<SyncReport>>, quiet: bool) {
    match result {
        Some(Ok(r)) => {
            if !(quiet && r.hidden + r.restored == 0 && r.stuck.is_empty()) {
                log::info!(
                    "icônes rangées : {} masquées, {} rendues ({} icônes sur le bureau)",
                    r.hidden,
                    r.restored,
                    r.on_desktop
                );
            }
            if !r.not_found.is_empty() {
                log::info!(
                    "icônes rangées absentes du bureau de l'Explorateur : {}",
                    list(&r.not_found)
                );
            }
            if !r.stuck.is_empty() {
                log::warn!(
                    "icônes rangées restées à l'écran (l'Explorateur refuse de les déplacer) : {}",
                    list(&r.stuck)
                );
            }
        }
        Some(Err(e)) => log::warn!("icônes rangées : {e:#}"),
        None => {}
    }
}

/// Quelques chemins, pour le journal.
fn list(paths: &[PathBuf]) -> String {
    let mut out: Vec<String> = paths
        .iter()
        .take(8)
        .map(|p| p.display().to_string())
        .collect();
    if paths.len() > 8 {
        out.push(format!("… (+{})", paths.len() - 8));
    }
    out.join(" ; ")
}

/// Secours (`tidy --restore-desktop`) : ramène à une place libre visible les icônes
/// restées hors de l'écran sans entrée au journal (Windows). À appeler après
/// [`restore_all`].
pub fn rescue_offscreen(store: &Store) -> usize {
    let Some(icons) = Named::current() else {
        return 0;
    };
    match icon_stash::rescue_offscreen(store, &icons) {
        Ok(n) => n,
        Err(e) => {
            log::error!("icônes hors de l'écran non ramenées : {e:#}");
            0
        }
    }
}

/// Éléments sortis d'une boîte en les lâchant sur le bureau, en `at` : leurs icônes
/// y reviendront (Windows) à la prochaine synchronisation, au lieu de leur place
/// d'avant le rangement. Noms tels que rangés dans les boîtes. Prend le verrou du
/// journal et interroge l'Explorateur : jamais sur le fil de l'interface.
pub fn return_at(store: &Store, names: &[String], at: Point) {
    let Some(icons) = Named::current() else {
        return;
    };
    let dirs = desktop_dirs();
    let spots: Vec<(PathBuf, IconPos)> = names
        .iter()
        .filter_map(|name| item_path(&dirs, name))
        .enumerate()
        .filter_map(|(i, path)| Some((path, icons.spot_at(at, i)?)))
        .collect();
    if let Err(e) = icon_stash::set_return_spots(store, &spots) {
        log::warn!("place des icônes rendues au bureau : {e:#}");
    }
}

/// Rend toutes les icônes masquées par Tidy (quitter, désinstaller, secours).
pub fn restore_all(store: &Store) -> usize {
    let Some(icons) = Named::current() else {
        return 0;
    };
    match icon_stash::restore_all(store, &icons) {
        Ok(n) => n,
        Err(e) => {
            log::error!("icônes rangées non rendues : {e:#} (essayer `tidy --restore-desktop`)");
            0
        }
    }
}
