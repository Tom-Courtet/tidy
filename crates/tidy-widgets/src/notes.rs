//! iNotes : notes posées sur le bureau, une par widget.
//!
//! Le contenu d'une note vit dans son propre fichier, `<données>/notes/<id>.json`
//! (texte, couleur, dates), pas dans `desktop.json` : l'instance du widget ne garde que
//! l'identifiant de la note. Retirer le widget du bureau garde la note (« archivée »,
//! visible dans « Gérer les notes » de la fenêtre principale) ; elle n'est jamais
//! supprimée, seulement mise à la corbeille sur demande.
//!
//! Les écritures passent par un fil à part ([`queue_write`]), qui regroupe les frappes
//! rapprochées : l'interface ne touche pas au disque.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender};
use std::time::{Duration, Instant};

use egui::{Color32, CornerRadius, RichText, Ui};
use jiff::{Timestamp, ZonedDateTime};
use serde::{Deserialize, Serialize};
use tidy_ui::widgets::{SWATCHES, ScrollAreaExt};
use tidy_ui::{icons, t, theme, widgets};
use uuid::Uuid;

use crate::{Widget, WidgetAction, WidgetCx, WidgetKind};

pub fn kind() -> WidgetKind {
    WidgetKind {
        id: "notes",
        name_key: "widgets.notes_name",
        icon: icons::NOTE,
        default_size: [240.0, 200.0],
        create: |v| {
            Box::new(NoteWidget::new(
                serde_json::from_value(v.clone()).unwrap_or_default(),
            ))
        },
    }
}

/// Couleurs des notes (indices dans [`SWATCHES`]) : jaune, lime, bleu ciel, rose,
/// violet, gris.
const COLOR_SWATCHES: [usize; 6] = [8, 5, 6, 11, 4, 1];

/// Couleur de fond d'une note d'après son indice.
pub fn note_color(index: u8) -> Color32 {
    let i = COLOR_SWATCHES
        .get(usize::from(index))
        .copied()
        .unwrap_or(COLOR_SWATCHES[0]);
    SWATCHES[i]
}

/// Une note, telle qu'enregistrée.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Note {
    pub id: Uuid,
    #[serde(default)]
    pub text: String,
    /// Indice de couleur (voir [`note_color`]).
    #[serde(default)]
    pub color: u8,
    pub created: Timestamp,
    pub updated: Timestamp,
}

impl Note {
    pub fn new(id: Uuid) -> Self {
        let now = Timestamp::now();
        Self {
            id,
            text: String::new(),
            color: 0,
            created: now,
            updated: now,
        }
    }

    /// Titre : première ligne non vide, coupée.
    pub fn title(&self) -> String {
        let line = self
            .text
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .unwrap_or_default();
        widgets::truncate(line, 48)
    }

    /// Le texte contient `query` (sans tenir compte de la casse).
    pub fn matches(&self, query: &str) -> bool {
        let q = query.trim().to_lowercase();
        q.is_empty() || self.text.to_lowercase().contains(&q)
    }
}

/// Dossier des notes.
pub fn notes_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("notes")
}

pub fn note_path(data_dir: &Path, id: Uuid) -> PathBuf {
    notes_dir(data_dir).join(format!("{id}.json"))
}

/// Lit une note (`None` si elle n'existe pas ou est illisible).
pub fn load(data_dir: &Path, id: Uuid) -> Option<Note> {
    read_note(data_dir, id).ok().flatten()
}

/// Lit une note : `Ok(None)` si le fichier n'existe pas, `Err` s'il existe mais ne se
/// lit pas (erreur d'accès, contenu abîmé ou d'une autre version).
fn read_note(data_dir: &Path, id: Uuid) -> Result<Option<Note>, ()> {
    let bytes = match std::fs::read(note_path(data_dir, id)) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            log::warn!("note {id} illisible : {e}");
            return Err(());
        }
    };
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|e| log::warn!("note {id} illisible : {e}"))
}

/// Met de côté le fichier illisible d'une note (`<id>.json.bad-<horodatage>`), pour
/// qu'une note neuve ne l'écrase jamais. Rend `false` si le fichier est resté en place.
fn set_aside(data_dir: &Path, id: Uuid) -> bool {
    let path = note_path(data_dir, id);
    let stamp = Timestamp::now().as_millisecond();
    let bad = notes_dir(data_dir).join(format!("{id}.json.bad-{stamp}"));
    match std::fs::rename(&path, &bad) {
        Ok(()) => {
            log::warn!("note {id} illisible, mise de côté : {}", bad.display());
            true
        }
        Err(e) => {
            log::error!("note {id} illisible et non mise de côté : {e}");
            !path.exists()
        }
    }
}

/// Enregistre une note tout de suite (écriture atomique).
pub fn save(data_dir: &Path, note: &Note) -> Result<(), String> {
    let bytes = serde_json::to_vec_pretty(note).map_err(|e| e.to_string())?;
    let dir = notes_dir(data_dir);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    tidy_core::store::write_atomic(&note_path(data_dir, note.id), &bytes)
        .map_err(|e| format!("{e:#}"))
}

/// Toutes les notes du dossier, la plus récemment modifiée d'abord.
pub fn list(data_dir: &Path) -> Vec<Note> {
    let Ok(entries) = std::fs::read_dir(notes_dir(data_dir)) else {
        return Vec::new();
    };
    let mut notes: Vec<Note> = entries
        .flatten()
        .filter_map(|e| {
            let path = e.path();
            if path.extension().is_none_or(|x| x != "json") {
                return None;
            }
            let bytes = std::fs::read(&path).ok()?;
            serde_json::from_slice(&bytes).ok()
        })
        .collect();
    notes.sort_by_key(|n| std::cmp::Reverse(n.updated));
    notes
}

/// Délai de regroupement des écritures d'une note.
const WRITE_DELAY: Duration = Duration::from_millis(250);

/// Travail du fil des écritures.
enum Job {
    Write(PathBuf, Note),
    /// Écrire tout de suite ce qui attend, puis répondre.
    Flush(SyncSender<()>),
}

/// Fil des écritures, lancé à la première note enregistrée.
static WRITER: OnceLock<Option<Sender<Job>>> = OnceLock::new();

/// Enregistre une note sur le fil des écritures : les écritures rapprochées d'une même
/// note n'en font qu'une, environ 250 ms plus tard.
pub fn queue_write(data_dir: &Path, note: &Note) {
    let writer = WRITER.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<Job>();
        std::thread::Builder::new()
            .name("tidy-notes".into())
            .spawn(move || writer_loop(&rx))
            .inspect_err(|e| log::error!("fil des notes : {e}"))
            .ok()?;
        Some(tx)
    });
    let sent = writer.as_ref().is_some_and(|tx| {
        tx.send(Job::Write(data_dir.to_path_buf(), note.clone()))
            .is_ok()
    });
    if !sent && let Err(e) = save(data_dir, note) {
        log::error!("note {} non enregistrée : {e}", note.id);
    }
}

/// Écrit tout de suite les notes en attente (avant la fin du processus). Attend au
/// plus 2 s.
pub fn flush_writes() {
    let Some(Some(tx)) = WRITER.get() else {
        return;
    };
    let (ack_tx, ack) = mpsc::sync_channel(1);
    if tx.send(Job::Flush(ack_tx)).is_ok() {
        let _ = ack.recv_timeout(Duration::from_secs(2));
    }
}

fn writer_loop(rx: &Receiver<Job>) {
    let mut pending: HashMap<Uuid, (PathBuf, Note)> = HashMap::new();
    let mut deadline: Option<Instant> = None;
    loop {
        let job = match deadline {
            None => match rx.recv() {
                Ok(job) => Some(job),
                Err(_) => return,
            },
            Some(at) => match rx.recv_timeout(at.saturating_duration_since(Instant::now())) {
                Ok(job) => Some(job),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => {
                    write_all(&mut pending);
                    return;
                }
            },
        };
        match job {
            Some(Job::Write(data_dir, note)) => {
                pending.insert(note.id, (data_dir, note));
                deadline.get_or_insert_with(|| Instant::now() + WRITE_DELAY);
            }
            Some(Job::Flush(ack)) => {
                write_all(&mut pending);
                deadline = None;
                let _ = ack.send(());
            }
            None => {
                write_all(&mut pending);
                deadline = None;
            }
        }
    }
}

fn write_all(pending: &mut HashMap<Uuid, (PathBuf, Note)>) {
    for (data_dir, note) in pending.drain().map(|(_, v)| v) {
        if let Err(e) = save(&data_dir, &note) {
            log::error!("note {} non enregistrée : {e}", note.id);
        }
    }
}

/// Regroupement par date de « Gérer les notes ».
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum DateGroup {
    Today,
    Yesterday,
    ThisWeek,
    ThisMonth,
    Older,
}

impl DateGroup {
    pub fn label(self) -> &'static str {
        match self {
            DateGroup::Today => t!("widgets.notes_today"),
            DateGroup::Yesterday => t!("widgets.notes_yesterday"),
            DateGroup::ThisWeek => t!("widgets.notes_this_week"),
            DateGroup::ThisMonth => t!("widgets.notes_this_month"),
            DateGroup::Older => t!("widgets.notes_older"),
        }
    }

    /// Groupe d'une date de modification, vue depuis `now` (dans le fuseau de `now`).
    /// La semaine commence le lundi.
    pub fn of(when: Timestamp, now: &ZonedDateTime) -> DateGroup {
        let day = when.to_zoned_datetime(now.time_zone().clone()).date();
        let today = now.date();
        if day >= today {
            return DateGroup::Today;
        }
        if today.yesterday().is_ok_and(|y| day == y) {
            return DateGroup::Yesterday;
        }
        let monday_offset = i64::from(today.weekday().to_monday_zero_offset());
        let week_start = today.checked_sub(jiff::Span::new().days(monday_offset));
        if week_start.is_ok_and(|w| day >= w) {
            return DateGroup::ThisWeek;
        }
        if day.year() == today.year() && day.month() == today.month() {
            return DateGroup::ThisMonth;
        }
        DateGroup::Older
    }
}

/// Réglages du widget : seulement l'identifiant de sa note.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NoteSettings {
    pub note: Uuid,
}

impl Default for NoteSettings {
    fn default() -> Self {
        Self {
            note: Uuid::new_v4(),
        }
    }
}

pub struct NoteWidget {
    s: NoteSettings,
    /// Note lue au premier affichage.
    note: Option<Note>,
    /// Le fichier de la note existe mais n'a pu être ni lu ni mis de côté : rien n'est
    /// écrit, pour ne jamais l'écraser.
    read_only: bool,
}

impl NoteWidget {
    pub fn new(s: NoteSettings) -> Self {
        Self {
            s,
            note: None,
            read_only: false,
        }
    }

    /// Lit la note au premier affichage, ou la crée. Un fichier illisible est mis de
    /// côté avant d'écrire une note neuve, jamais écrasé.
    fn note(&mut self, data_dir: &Path) -> &mut Note {
        let id = self.s.note;
        if self.note.is_none() {
            let note = match read_note(data_dir, id) {
                Ok(Some(note)) => note,
                Ok(None) => {
                    let note = Note::new(id);
                    queue_write(data_dir, &note);
                    note
                }
                Err(()) => {
                    let note = Note::new(id);
                    if set_aside(data_dir, id) {
                        queue_write(data_dir, &note);
                    } else {
                        self.read_only = true;
                    }
                    note
                }
            };
            self.note = Some(note);
        }
        self.note.get_or_insert_with(|| Note::new(id))
    }
}

impl Widget for NoteWidget {
    fn ui(&mut self, ui: &mut Ui, cx: &mut WidgetCx) {
        let data_dir = cx.data_dir.clone();
        let id = egui::Id::unique(("tidy-note", self.s.note));
        let note = self.note(&data_dir);
        let rect = ui.max_rect();
        let fill = note_color(note.color);
        let ink = theme::on(fill);
        ui.painter().rect_filled(rect, CornerRadius::same(10), fill);
        let inner = rect.shrink(8.0);
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(inner));
        child.visuals_mut().extreme_bg_color = fill;
        child.visuals_mut().selection.bg_fill = ink.gamma_multiply(0.25);
        child.visuals_mut().text_cursor.stroke.color = ink;
        let changed = egui::ScrollArea::vertical()
            .id_salt(id.with("défilement"))
            .auto_shrink(false)
            .show_guarded(&mut child, |ui| {
                ui.add_sized(
                    ui.available_size(),
                    egui::TextEdit::multiline(&mut note.text)
                        .id(id)
                        .frame(egui::Frame::NONE)
                        .text_color(ink)
                        .font(egui::FontId::proportional(theme::SIZE_M))
                        .hint_text(
                            RichText::new(t!("widgets.notes_hint")).color(ink.gamma_multiply(0.5)),
                        ),
                )
                .changed()
            })
            .inner;
        if changed {
            note.updated = Timestamp::now();
            let note = note.clone();
            if !self.read_only {
                queue_write(&data_dir, &note);
            }
        }
    }

    fn settings_ui(&mut self, ui: &mut Ui, cx: &mut WidgetCx) -> bool {
        let data_dir = cx.data_dir.clone();
        let note = self.note(&data_dir);
        ui.label(t!("widgets.notes_color"));
        let mut picked = None;
        ui.horizontal_wrapped(|ui| {
            for i in 0..COLOR_SWATCHES.len() as u8 {
                if widgets::swatch(ui, note_color(i), note.color == i).clicked() {
                    picked = Some(i);
                }
            }
        });
        if let Some(i) = picked
            && i != note.color
        {
            note.color = i;
            note.updated = Timestamp::now();
            let note = note.clone();
            if !self.read_only {
                queue_write(&data_dir, &note);
            }
        }
        ui.add_space(8.0);
        widgets::hint(ui, t!("widgets.notes_file_hint"));
        if ui
            .button(format!("{}  {}", icons::LIST, t!("widgets.notes_manage")))
            .clicked()
        {
            cx.actions.push(WidgetAction::OpenManager("widgets".into()));
        }
        // La couleur est dans le fichier de la note : les réglages de l'instance ne
        // changent pas.
        false
    }

    fn save(&self) -> serde_json::Value {
        serde_json::to_value(&self.s).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_are_saved_listed_and_searched() {
        let dir = tempfile::tempdir().unwrap();
        assert!(list(dir.path()).is_empty());
        let mut a = Note::new(Uuid::new_v4());
        a.text = "\n  Courses  \nlait, pain".into();
        save(dir.path(), &a).unwrap();
        let mut b = Note::new(Uuid::new_v4());
        b.text = "Appeler Paul".into();
        b.updated = a
            .updated
            .checked_add(jiff::SignedDuration::from_secs(60))
            .unwrap();
        save(dir.path(), &b).unwrap();
        // Un fichier étranger est ignoré.
        std::fs::write(notes_dir(dir.path()).join("autre.txt"), "x").unwrap();
        let all = list(dir.path());
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].id, b.id, "la plus récente d'abord");
        assert_eq!(load(dir.path(), a.id).unwrap(), a);
        assert_eq!(a.title(), "Courses");
        assert!(a.matches("PAIN") && a.matches("") && !a.matches("paul"));
        assert_eq!(Note::new(Uuid::new_v4()).title(), "");
    }

    #[test]
    fn queued_writes_land_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let mut note = Note::new(Uuid::new_v4());
        for i in 0..5 {
            note.text = format!("version {i}");
            queue_write(dir.path(), &note);
        }
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            if load(dir.path(), note.id).is_some_and(|n| n.text == "version 4") {
                break;
            }
            assert!(std::time::Instant::now() < deadline, "note pas écrite");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Avant la fin du processus : ce qui attend est écrit tout de suite.
    #[test]
    fn flush_writes_pending_notes_now() {
        let dir = tempfile::tempdir().unwrap();
        let mut note = Note::new(Uuid::new_v4());
        note.text = "dernier mot".into();
        queue_write(dir.path(), &note);
        flush_writes();
        assert_eq!(load(dir.path(), note.id).unwrap().text, "dernier mot");
    }

    #[test]
    fn unreadable_note_is_set_aside_not_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let mut w = NoteWidget::new(NoteSettings::default());
        let id = w.s.note;
        std::fs::create_dir_all(notes_dir(dir.path())).unwrap();
        std::fs::write(note_path(dir.path(), id), b"{\"texte\": \"abime\"").unwrap();
        assert_eq!(w.note(dir.path()).text, "");
        assert!(!w.read_only);
        let kept: Vec<_> = std::fs::read_dir(notes_dir(dir.path()))
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().contains(".json.bad-"))
            .collect();
        assert_eq!(kept.len(), 1, "fichier illisible mis de côté");
        assert_eq!(
            std::fs::read(kept[0].path()).unwrap(),
            b"{\"texte\": \"abime\"",
            "contenu intact"
        );
        // Une note absente est simplement créée.
        let mut fresh = NoteWidget::new(NoteSettings::default());
        fresh.note(dir.path());
        assert!(!fresh.read_only);
    }

    #[test]
    fn widget_keeps_its_note_id() {
        let w = NoteWidget::new(NoteSettings::default());
        let saved = w.save();
        let again: NoteSettings = serde_json::from_value(saved.clone()).unwrap();
        assert_eq!(again, w.s);
        // Deux nouvelles notes n'ont pas le même identifiant.
        assert_ne!(NoteSettings::default(), NoteSettings::default());
    }

    #[test]
    fn date_groups() {
        let tz = jiff::tz::TimeZone::get("Europe/Paris").unwrap();
        // Jeudi 26 novembre 2026, 15 h.
        let now: ZonedDateTime = "2026-11-26T15:00:00[Europe/Paris]".parse().unwrap();
        let at = |s: &str| -> Timestamp {
            let z: ZonedDateTime = format!("{s}[Europe/Paris]").parse().unwrap();
            z.with_time_zone(tz.clone()).timestamp()
        };
        assert_eq!(
            DateGroup::of(at("2026-11-26T08:00:00"), &now),
            DateGroup::Today
        );
        assert_eq!(
            DateGroup::of(at("2026-11-25T23:59:00"), &now),
            DateGroup::Yesterday
        );
        // Lundi de la même semaine.
        assert_eq!(
            DateGroup::of(at("2026-11-23T09:00:00"), &now),
            DateGroup::ThisWeek
        );
        assert_eq!(
            DateGroup::of(at("2026-11-02T09:00:00"), &now),
            DateGroup::ThisMonth
        );
        assert_eq!(
            DateGroup::of(at("2026-10-31T09:00:00"), &now),
            DateGroup::Older
        );
        assert!(DateGroup::Today < DateGroup::Older);
    }

    #[test]
    fn colors_fall_back_to_yellow() {
        assert_eq!(note_color(0), SWATCHES[8]);
        assert_eq!(note_color(200), SWATCHES[8]);
    }
}
