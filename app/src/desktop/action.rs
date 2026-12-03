//! Ce que l'utilisateur demande depuis une boîte, un menu ou une fenêtre flottante.
//! Le dessin ne modifie rien : il rend des [`Action`], appliquées ensuite par
//! [`super::Desktop`].

use std::path::PathBuf;

use tidy_core::category::Category;
use tidy_core::geometry::Rect;
use tidy_core::model::{BoxId, ListColumn, SortKey, ViewMode};

/// Une demande de l'utilisateur. Les éléments sont désignés par leur nom dans le dossier
/// de la boîte (le bureau, ou le dossier affiché par un portail).
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    // --- Éléments ---
    Open {
        b: BoxId,
        names: Vec<String>,
    },
    /// Menu d'éléments : natif si possible, sinon celui de Tidy.
    ItemMenu {
        b: BoxId,
        names: Vec<String>,
    },
    Reveal {
        b: BoxId,
        name: String,
    },
    /// Commencer à renommer (édition sous l'icône).
    StartRename {
        b: BoxId,
        name: String,
    },
    Rename {
        b: BoxId,
        old: String,
        new: String,
    },
    /// Demander confirmation avant la corbeille.
    AskTrash {
        b: BoxId,
        names: Vec<String>,
    },
    Trash {
        b: BoxId,
        names: Vec<String>,
    },
    CopyPath {
        b: BoxId,
        names: Vec<String>,
    },
    RemoveFromBox {
        b: BoxId,
        names: Vec<String>,
    },
    /// Fichiers déposés dans la boîte (glisser-déposer du système).
    DropFiles {
        b: BoxId,
        paths: Vec<PathBuf>,
        before: Option<String>,
    },
    /// Début d'un glisser d'éléments hors de la boîte.
    StartDrag {
        b: BoxId,
        names: Vec<String>,
    },
    /// Fin d'un glisser interne (repli sans glisser du système) ; `before` : élément de
    /// la boîte d'origine sous la souris.
    EndDrag {
        b: BoxId,
        before: Option<String>,
    },

    // --- Boîte ---
    BoxMenu {
        b: BoxId,
    },
    StartRenameBox {
        b: BoxId,
    },
    RenameBox {
        b: BoxId,
        name: String,
    },
    SetSort {
        b: BoxId,
        key: SortKey,
    },
    ToggleDescending {
        b: BoxId,
    },
    ToggleGroupByDate {
        b: BoxId,
    },
    SetView {
        b: BoxId,
        view: ViewMode,
    },
    /// Vue en liste : afficher ou cacher une colonne.
    ToggleListColumn {
        b: BoxId,
        column: ListColumn,
    },
    /// Ranger un élément système (Corbeille, Ce PC…) dans la boîte.
    AddSystemItem {
        b: BoxId,
        id: String,
    },
    /// Cacher la boîte (ses éléments restent rangés).
    HideBox {
        b: BoxId,
    },
    /// Grille libre : supprimer les cases vides (les éléments se suivent à nouveau).
    CompactGrid {
        b: BoxId,
    },
    SetIconSize {
        b: BoxId,
        size: f32,
    },
    /// « Compacter » : côté vers lequel tasser les icônes, ou `None` (désactivé).
    SetCompact {
        b: BoxId,
        side: Option<tidy_core::model::CompactSide>,
    },
    ToggleRoll {
        b: BoxId,
    },
    ToggleAutoRoll {
        b: BoxId,
    },
    Appearance {
        b: BoxId,
    },
    NewPortal {
        near: BoxId,
    },
    /// Nouvelle boîte, à côté d'une autre, ou sur un cadre donné (dessin sur le bureau).
    NewBox {
        near: Option<BoxId>,
        rect: Option<Rect>,
    },
    NewTab {
        b: BoxId,
    },
    SelectTab {
        b: BoxId,
        index: usize,
    },
    RenameTab {
        b: BoxId,
        index: usize,
        name: String,
    },
    MergeWith {
        b: BoxId,
        other: BoxId,
    },
    DetachTab {
        b: BoxId,
        index: usize,
    },
    AskDeleteBox {
        b: BoxId,
    },
    DeleteBox {
        b: BoxId,
    },

    // --- Portails ---
    /// Entrer dans un sous-dossier du dossier affiché.
    PortalEnter {
        b: BoxId,
        name: String,
    },
    /// Revenir à un niveau du fil d'Ariane (0 : le dossier du portail).
    PortalUp {
        b: BoxId,
        depth: usize,
    },

    // --- Bandeau des non affectées ---
    ApplyRules,
    DismissUnassigned,

    // --- Lot M : ce qui manquait aux boîtes par rapport à l'original ---
    /// Recherche dans la barre de titre (affichée ou non).
    ToggleSearchInTitle {
        b: BoxId,
    },
    /// Geler la boîte : ni déplacement ni redimensionnement.
    ToggleFreeze {
        b: BoxId,
    },
    ToggleExcludeQuickHide {
        b: BoxId,
    },
    ToggleExcludeQuickAccess {
        b: BoxId,
    },
    /// Vider le cache d'icônes de la boîte et relire son dossier.
    RefreshIcons {
        b: BoxId,
    },
    /// « Ranger ici » : cocher ou décocher la boîte comme cible d'une catégorie
    /// (`None` : le fourre-tout).
    ToggleRuleTarget {
        b: BoxId,
        category: Option<Category>,
    },
    /// Fenêtre principale, page Rangement.
    OpenRules,
    /// Fenêtre principale, page Boîtes, cette boîte dépliée.
    BoxSettings {
        b: BoxId,
    },
    // --- Lot F : boîte privée (voir `super::vault`) ---
    Vault(super::vault::VaultAction),
}
