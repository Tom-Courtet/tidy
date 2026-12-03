//! Conversions pures (pixels, rectangles, seuils, chemins), sans appel système :
//! testées sur tous les OS, utilisées par `windows/` et `macos/`.

// Chaque OS n'en utilise qu'une partie.
#![allow(dead_code)]

use std::time::{Duration, Instant};

use tidy_core::geometry::{Point, Rect};

use crate::ResizeStep;

/// Côté maximal d'une icône demandée, en pixels (au-delà, on réduit).
pub const MAX_ICON_PX: u32 = 1024;

/// Côté minimal, en points, d'un rectangle tracé sur le bureau pour qu'il compte comme
/// « dessiner une boîte » (en dessous : simple clic ou petit glissé).
pub const MIN_SELECTION_SIDE: f32 = 32.0;

/// Taille de l'icône réellement demandée au système (1 à [`MAX_ICON_PX`]).
pub fn icon_side(size_px: u32) -> u32 {
    size_px.clamp(1, MAX_ICON_PX)
}

/// Une composante prémultipliée `c` (0 à `a`) ramenée à sa valeur d'origine.
fn unpremultiply(c: u8, a: u8) -> u8 {
    match a {
        0 => 0,
        255 => c,
        a => ((u32::from(c) * 255 + u32::from(a) / 2) / u32::from(a)).min(255) as u8,
    }
}

/// RGBA prémultiplié → RGBA non prémultiplié, sur place.
pub fn unpremultiply_rgba(rgba: &mut [u8]) {
    for px in rgba.as_chunks_mut::<4>().0 {
        let a = px[3];
        if a == 0 {
            px[..3].fill(0);
        } else {
            for c in &mut px[..3] {
                *c = unpremultiply(*c, a);
            }
        }
    }
}

/// Pixels BGRA 32 bits (DIB de Windows) → RGBA non prémultiplié.
///
/// Trois cas :
/// - aucun pixel n'a d'alpha (tout à 0) : image sans canal alpha (vieilles icônes,
///   miniatures JPEG), rendue opaque ;
/// - une composante dépasse son alpha : l'image n'est pas prémultipliée, on ne fait
///   que réordonner les octets ;
/// - sinon : alpha prémultiplié (cas normal des icônes), on le retire.
pub fn bgra_to_rgba(bgra: &[u8]) -> Vec<u8> {
    let pixels = bgra.as_chunks::<4>().0;
    let no_alpha = pixels.iter().all(|px| px[3] == 0);
    let straight = !no_alpha && pixels.iter().any(|px| px[..3].iter().any(|&c| c > px[3]));
    let mut out = Vec::with_capacity(pixels.len() * 4);
    for &[b, g, r, a] in pixels {
        if no_alpha {
            out.extend_from_slice(&[r, g, b, 255]);
        } else if straight {
            out.extend_from_slice(&[r, g, b, a]);
        } else {
            out.extend_from_slice(&[
                unpremultiply(r, a),
                unpremultiply(g, a),
                unpremultiply(b, a),
                a,
            ]);
        }
    }
    out
}

/// Masque d'une icône appliqué à ses pixels RGBA, si elle n'a pas de transparence
/// propre (tous les pixels opaques) : blanc dans le masque = transparent.
pub fn apply_icon_mask(rgba: &mut [u8], mask: &[u8]) {
    let pixels = rgba.as_chunks_mut::<4>().0;
    if pixels.iter().any(|px| px[3] < 255) {
        return;
    }
    for (px, m) in pixels.iter_mut().zip(mask.as_chunks::<4>().0) {
        if m[0] > 127 {
            *px = [0, 0, 0, 0];
        }
    }
}

/// Variables `%NOM%` remplacées par leur valeur (`lookup`) ; une variable inconnue
/// reste telle quelle.
pub fn expand_env(text: &str, lookup: impl Fn(&str) -> Option<String>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let Some(end) = after.find('%') else {
            out.push_str(&rest[start..]);
            return out;
        };
        let name = &after[..end];
        match lookup(name).filter(|_| !name.is_empty()) {
            Some(value) => out.push_str(&value),
            None => {
                out.push('%');
                out.push_str(name);
                out.push('%');
            }
        }
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    out
}

/// Longueur en pixels sur l'axe `axis` (0 : largeur, 1 : hauteur) ramenée au pas,
/// mesures en points multipliées par `scale`. Arrondie au-dessus : la boîte qui la
/// reçoit trouve bien `n` cases entières. Pas nul : inchangée.
pub fn snap_length(len: i32, step: &ResizeStep, axis: usize, scale: f32) -> i32 {
    if step.step[axis] <= 0.0 {
        return len;
    }
    let base = step.base[axis] * scale;
    let min = step.min[axis] * scale;
    let step = step.step[axis] * scale;
    let fewest = ((min - base) / step).ceil().max(1.0);
    let n = ((len as f32 - base) / step).round().max(fewest);
    (base + n * step).ceil() as i32
}

/// Rectangle (gauche, haut, droite, bas, en pixels) proposé par Windows pendant qu'on
/// tire le bord `edge` (`WMSZ_*`), ramené au pas `step` : le côté tiré bouge, le côté
/// opposé reste en place.
pub fn snap_sizing(rect: [i32; 4], edge: u32, step: &ResizeStep, scale: f32) -> [i32; 4] {
    let [mut left, mut top, mut right, mut bottom] = rect;
    // WMSZ_LEFT, WMSZ_TOPLEFT, WMSZ_BOTTOMLEFT ; WMSZ_TOP, WMSZ_TOPLEFT, WMSZ_TOPRIGHT.
    let moves_left = matches!(edge, 1 | 4 | 7);
    let moves_top = matches!(edge, 3..=5);
    let w = snap_length(right - left, step, 0, scale);
    let h = snap_length(bottom - top, step, 1, scale);
    if moves_left {
        left = right - w;
    } else {
        right = left + w;
    }
    if moves_top {
        top = bottom - h;
    } else {
        bottom = top + h;
    }
    [left, top, right, bottom]
}

/// Rectangle (en points) tracé de `start` à `end`, s'il est assez grand pour dessiner
/// une boîte : au moins `min_side` points de large **et** de haut.
pub fn selection_rect(start: Point, end: Point, min_side: f32) -> Option<Rect> {
    let (x, y) = (start.x.min(end.x), start.y.min(end.y));
    let (w, h) = ((start.x - end.x).abs(), (start.y - end.y).abs());
    (w >= min_side && h >= min_side).then(|| Rect::new(x, y, w, h))
}

/// Un écran vu en pixels physiques et en points (voir `windows/screens.rs`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PhysicalScreen {
    /// Cadre physique : gauche, haut, droite, bas (droite et bas exclus).
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
    /// Origine du cadre logique, en points.
    pub origin: Point,
    /// Pixels physiques par point.
    pub scale: f32,
}

/// Point physique → points, avec l'échelle de l'écran qui le contient. Hors de tout
/// écran : l'écran le plus proche, sinon les pixels tels quels.
pub fn physical_to_points(x: i32, y: i32, screens: &[PhysicalScreen]) -> Point {
    let inside = |s: &&PhysicalScreen| x >= s.left && x < s.right && y >= s.top && y < s.bottom;
    let gap = |s: &&PhysicalScreen| {
        let dx = (s.left - x).max(0).max(x - (s.right - 1)).max(0) as i64;
        let dy = (s.top - y).max(0).max(y - (s.bottom - 1)).max(0) as i64;
        dx * dx + dy * dy
    };
    match screens
        .iter()
        .find(inside)
        .or_else(|| screens.iter().min_by_key(gap))
    {
        Some(s) if s.scale > 0.0 => Point {
            x: s.origin.x + (x - s.left) as f32 / s.scale,
            y: s.origin.y + (y - s.top) as f32 / s.scale,
        },
        _ => Point {
            x: x as f32,
            y: y as f32,
        },
    }
}

/// Chemin tel que le Shell de Windows l'accepte : sans le préfixe `\\?\` des chemins
/// longs (`\\?\UNC\serveur\…` redevient `\\serveur\…`).
pub fn shell_path(path: &str) -> String {
    if let Some(rest) = path.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = path.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        path.to_string()
    }
}

/// Que faire après un premier essai d'ouverture refusé (`ShellExecuteExW` avec le
/// dossier de travail, sans message de Windows) ?
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenRetry {
    /// Nouvel essai **sans** dossier de travail : le dossier est injoignable (lecteur
    /// ou partage réseau, VPN) ; l'Explorateur lance quand même le raccourci.
    WithoutDir,
    /// Nouvel essai avec le même dossier, messages de Windows permis : fichier sans
    /// appli associée, Windows propose alors « Ouvrir avec ».
    ShowError,
    /// Pas de nouvel essai : l'erreur est rendue telle quelle.
    No,
}

/// Au-delà, le premier essai a déjà fait attendre l'utilisateur : pas de second.
pub const OPEN_RETRY_MAX_WAIT: Duration = Duration::from_secs(5);

/// Décide du second essai d'ouverture d'après le code d'erreur Windows du premier
/// (`None` : inconnu) et sa durée. Jamais après un refus de l'utilisateur
/// (`ERROR_CANCELLED`, contrôle de compte d'utilisateur refusé) : il reverrait la
/// question.
pub fn open_retry(code: Option<i32>, took: Duration) -> OpenRetry {
    /// ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_BAD_NETPATH,
    /// ERROR_BAD_NET_NAME, ERROR_DIRECTORY.
    const DIR_ERRORS: [i32; 5] = [2, 3, 53, 67, 267];
    /// ERROR_NO_ASSOCIATION.
    const NO_ASSOCIATION: i32 = 1155;
    if took > OPEN_RETRY_MAX_WAIT {
        return OpenRetry::No;
    }
    match code {
        Some(code) if DIR_ERRORS.contains(&code) => OpenRetry::WithoutDir,
        Some(NO_ASSOCIATION) => OpenRetry::ShowError,
        _ => OpenRetry::No,
    }
}

/// Disposition des icônes du bureau gardée en mémoire : un test de position par appui
/// sans interroger l'Explorateur (une centaine d'appels COM) à chaque fois.
#[derive(Debug, Clone)]
pub struct IconLayout {
    /// Heure de la lecture.
    pub read_at: Instant,
    /// Espacement des icônes (largeur, hauteur d'une case), en pixels.
    pub spacing: (i32, i32),
    /// Coin haut gauche de chaque icône, en coordonnées de la liste des icônes.
    pub positions: Vec<(i32, i32)>,
}

impl IconLayout {
    /// Durée de validité d'une lecture.
    pub const MAX_AGE: Duration = Duration::from_secs(10);

    /// Lecture assez récente pour servir ?
    pub fn fresh(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.read_at) < Self::MAX_AGE
    }

    /// Une icône occupe-t-elle ce point (coordonnées de la liste des icônes) ?
    pub fn hit(&self, x: i32, y: i32) -> bool {
        let (w, h) = (self.spacing.0.max(1), self.spacing.1.max(1));
        self.positions
            .iter()
            .any(|&(px, py)| (px..px + w).contains(&x) && (py..py + h).contains(&y))
    }
}

/// Double-clic sur le bureau : tombé sur le vide ? Icônes masquées (`view_visible`
/// faux) : oui, il n'y a rien d'autre. Sinon, seulement si la liste a répondu qu'aucune
/// icône n'est sélectionnée ; sans réponse (Explorateur lent), non : mieux vaut rater
/// un double-clic que créer une boîte sur le double-clic d'une icône.
pub fn empty_click(view_visible: bool, selected: Option<usize>) -> bool {
    !view_visible || selected == Some(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn premultiplied_icons_are_restored() {
        // Rouge pur à moitié transparent : prémultiplié (128, 0, 0, 128).
        let bgra = [0, 0, 128, 128, 0, 0, 0, 0, 10, 20, 30, 255];
        assert_eq!(
            bgra_to_rgba(&bgra),
            vec![255, 0, 0, 128, 0, 0, 0, 0, 30, 20, 10, 255]
        );
    }

    #[test]
    fn images_without_alpha_become_opaque() {
        let bgra = [1, 2, 3, 0, 4, 5, 6, 0];
        assert_eq!(bgra_to_rgba(&bgra), vec![3, 2, 1, 255, 6, 5, 4, 255]);
    }

    #[test]
    fn straight_alpha_is_left_alone() {
        // 200 > 100 : impossible en prémultiplié, l'image est en alpha direct.
        let bgra = [0, 0, 200, 100, 50, 50, 50, 255];
        assert_eq!(bgra_to_rgba(&bgra), vec![200, 0, 0, 100, 50, 50, 50, 255]);
    }

    #[test]
    fn incomplete_pixels_are_ignored() {
        assert_eq!(bgra_to_rgba(&[1, 2, 3, 255, 9]), vec![3, 2, 1, 255]);
    }

    #[test]
    fn unpremultiply_in_place() {
        let mut rgba = [64, 32, 0, 128, 7, 7, 7, 0, 255, 255, 255, 255];
        unpremultiply_rgba(&mut rgba);
        assert_eq!(rgba, [128, 64, 0, 128, 0, 0, 0, 0, 255, 255, 255, 255]);
    }

    #[test]
    fn icon_mask_only_for_icons_without_alpha() {
        let white: [u8; 4] = [255, 255, 255, 255];
        let black: [u8; 4] = [0, 0, 0, 255];
        let mut opaque: Vec<u8> = [[10, 20, 30, 255], [40, 50, 60, 255]].concat();
        apply_icon_mask(&mut opaque, &[white, black].concat());
        assert_eq!(opaque, [[0, 0, 0, 0], [40, 50, 60, 255]].concat());
        // Transparence propre : le masque est ignoré.
        let mut alpha: Vec<u8> = [[10, 20, 30, 128], [40, 50, 60, 255]].concat();
        apply_icon_mask(&mut alpha, &[white, white].concat());
        assert_eq!(alpha, [[10, 20, 30, 128], [40, 50, 60, 255]].concat());
    }

    #[test]
    fn environment_variables_are_expanded() {
        let lookup = |name: &str| match name {
            "ProgramFiles" => Some(r"C:\Program Files".to_owned()),
            _ => None,
        };
        let x = |text: &str| expand_env(text, lookup);
        assert_eq!(
            x(r"%ProgramFiles%\Creo\creo.ico"),
            r"C:\Program Files\Creo\creo.ico"
        );
        assert_eq!(x(r"%Inconnue%\a.ico"), r"%Inconnue%\a.ico");
        assert_eq!(x("100% sûr"), "100% sûr");
        assert_eq!(x(r"C:\a.ico"), r"C:\a.ico");
    }

    #[test]
    fn resizing_goes_by_whole_cells() {
        // Marges de 12 × 40, cases de 80 × 100, au moins 160 × 90.
        let step = ResizeStep {
            base: [12.0, 40.0],
            step: [80.0, 100.0],
            min: [160.0, 90.0],
        };
        // Bord droit tiré : 3 colonnes, le bas suit la ligne la plus proche.
        assert_eq!(
            snap_sizing([100, 100, 350, 330], 2, &step, 1.0),
            [100, 100, 352, 340]
        );
        // Coin haut gauche à 150 % : la droite et le bas ne bougent pas.
        assert_eq!(
            snap_sizing([0, 0, 400, 400], 4, &step, 1.5),
            [22, 40, 400, 400]
        );
        // Jamais moins que le minimum (ici 2 colonnes, 1 ligne).
        assert_eq!(snap_length(20, &step, 0, 1.0), 172);
        assert_eq!(snap_length(20, &step, 1, 1.0), 140);
        // Pas nul : côté libre.
        let free_width = ResizeStep {
            step: [0.0, 100.0],
            ..step
        };
        assert_eq!(snap_length(333, &free_width, 0, 1.0), 333);
    }

    #[test]
    fn icon_side_is_bounded() {
        assert_eq!(icon_side(0), 1);
        assert_eq!(icon_side(48), 48);
        assert_eq!(icon_side(100_000), MAX_ICON_PX);
    }

    #[test]
    fn selection_needs_both_sides_above_threshold() {
        let p = |x, y| Point { x, y };
        assert_eq!(
            selection_rect(p(100.0, 80.0), p(20.0, 10.0), 32.0),
            Some(Rect::new(20.0, 10.0, 80.0, 70.0))
        );
        assert_eq!(selection_rect(p(0.0, 0.0), p(200.0, 10.0), 32.0), None);
        assert_eq!(selection_rect(p(0.0, 0.0), p(5.0, 5.0), 32.0), None);
        assert!(selection_rect(p(0.0, 0.0), p(32.0, 32.0), 32.0).is_some());
    }

    fn screens() -> Vec<PhysicalScreen> {
        vec![
            // Écran principal 2560×1440 à 200 % : 1280×720 points.
            PhysicalScreen {
                left: 0,
                top: 0,
                right: 2560,
                bottom: 1440,
                origin: Point { x: 0.0, y: 0.0 },
                scale: 2.0,
            },
            // À droite, 1920×1080 à 100 %.
            PhysicalScreen {
                left: 2560,
                top: 0,
                right: 4480,
                bottom: 1080,
                origin: Point { x: 2560.0, y: 0.0 },
                scale: 1.0,
            },
        ]
    }

    #[test]
    fn physical_points_use_their_screen_scale() {
        let s = screens();
        assert_eq!(
            physical_to_points(200, 100, &s),
            Point { x: 100.0, y: 50.0 }
        );
        assert_eq!(
            physical_to_points(2600, 100, &s),
            Point {
                x: 2600.0,
                y: 100.0
            }
        );
        // Sous le second écran (plus bas que lui) : le plus proche, le second.
        assert_eq!(
            physical_to_points(3000, 1200, &s),
            Point {
                x: 3000.0,
                y: 1200.0
            }
        );
        // Aucun écran : pixels tels quels.
        assert_eq!(physical_to_points(7, 9, &[]), Point { x: 7.0, y: 9.0 });
    }

    #[test]
    fn long_path_prefix_is_removed() {
        assert_eq!(
            shell_path(r"\\?\C:\Users\a\Desktop\x.txt"),
            r"C:\Users\a\Desktop\x.txt"
        );
        assert_eq!(shell_path(r"\\?\UNC\srv\share\f"), r"\\srv\share\f");
        assert_eq!(shell_path(r"C:\a"), r"C:\a");
    }

    #[test]
    fn open_is_retried_without_dir_only_for_unreachable_dirs() {
        let quick = Duration::from_millis(300);
        for code in [2, 3, 53, 67, 267] {
            assert_eq!(open_retry(Some(code), quick), OpenRetry::WithoutDir);
        }
        // Contrôle de compte refusé : jamais de nouvelle question.
        assert_eq!(open_retry(Some(1223), quick), OpenRetry::No);
        // Accès refusé, code inconnu : pas de nouvel essai.
        assert_eq!(open_retry(Some(5), quick), OpenRetry::No);
        assert_eq!(open_retry(None, quick), OpenRetry::No);
        // Sans appli associée : Windows propose « Ouvrir avec ».
        assert_eq!(open_retry(Some(1155), quick), OpenRetry::ShowError);
        // Premier essai déjà long : pas de second.
        let slow = Duration::from_secs(6);
        assert_eq!(open_retry(Some(53), slow), OpenRetry::No);
        assert_eq!(open_retry(Some(1155), slow), OpenRetry::No);
    }

    #[test]
    fn icon_layout_hit_and_age() {
        let now = Instant::now();
        let layout = IconLayout {
            read_at: now,
            spacing: (80, 100),
            positions: vec![(0, 0), (0, 100), (400, 300)],
        };
        assert!(layout.hit(10, 10));
        assert!(layout.hit(79, 199));
        assert!(layout.hit(450, 350));
        assert!(!layout.hit(80, 10));
        assert!(!layout.hit(200, 200));
        assert!(layout.fresh(now + Duration::from_secs(9)));
        assert!(!layout.fresh(now + Duration::from_secs(10)));
        // Espacement nul : une case d'un pixel.
        let tiny = IconLayout {
            spacing: (0, 0),
            ..layout
        };
        assert!(tiny.hit(400, 300));
        assert!(!tiny.hit(401, 300));
    }

    #[test]
    fn double_click_is_on_empty_desktop_only_when_known() {
        // Icônes masquées : toujours le vide.
        assert!(empty_click(false, None));
        assert!(empty_click(true, Some(0)));
        assert!(!empty_click(true, Some(2)));
        // Explorateur sans réponse : pas de boîte.
        assert!(!empty_click(true, None));
    }
}
