//! Icônes rangées (Windows) : masquées du bureau du système sur un fil à part, jamais
//! sur celui de l'interface (verrou du journal, appels à l'Explorateur qui peuvent
//! prendre des secondes).
//!
//! - Le fil de l'interface envoie la liste des éléments rangés, calculée depuis l'état
//!   en mémoire : le fil ne relit jamais `desktop.json` (un fichier illisible un
//!   instant rendrait toutes les icônes au bureau).
//! - Au plus une synchronisation par [`MIN_GAP`] : les demandes rapprochées (rafale
//!   d'événements de fichiers, déplacements d'icônes) n'en font qu'une.
//! - Sans demande, une vérification toutes les [`ICON_CHECK`] : l'Explorateur remet
//!   parfois à l'écran des icônes masquées (actualisation du bureau, nouvel élément,
//!   changement d'écran), et rien d'autre ne le signalerait.

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use tidy_core::Store;
use tidy_core::geometry::Point;

/// Vérification sans demande, à cet intervalle.
pub(super) const ICON_CHECK: Duration = Duration::from_secs(5);
/// Écart minimal entre deux passages chez l'Explorateur (synchronisation ou
/// vérification).
pub(super) const MIN_GAP: Duration = Duration::from_secs(1);
/// Délai de regroupement d'une demande : celles qui suivent de près n'en font qu'une.
const GATHER: Duration = Duration::from_millis(150);
/// Après un déplacement d'icône sur le bureau, synchronisations au bout de ces délais :
/// l'Explorateur peut remettre à l'écran les icônes rangées juste après le lâcher ou
/// un peu plus tard.
const ICON_MOVE_CHECKS: [Duration; 2] = [Duration::from_millis(300), Duration::from_millis(1200)];
/// Deux échéances plus proches que ceci n'en font qu'une.
const SAME_DEADLINE: Duration = Duration::from_millis(200);

/// Message du fil de l'interface (ou du crochet du système) au fil des icônes.
enum Msg {
    /// Éléments rangés à jour (noms des boîtes) ; synchronisation demandée.
    Boxed(Vec<String>),
    /// Synchronisation demandée, liste inchangée.
    Sync,
    /// Une icône a été déplacée sur le bureau du système.
    Moved,
    /// Éléments sortis d'une boîte en les lâchant sur le bureau, en `at` : leurs icônes
    /// y reviendront à la synchronisation suivante.
    ReturnAt { names: Vec<String>, at: Point },
}

/// Ce que le fil doit faire maintenant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Job {
    /// Synchronisation demandée.
    Sync,
    /// Vérification régulière.
    Check,
}

/// Échéancier du fil des icônes (logique pure, sans horloge propre).
#[derive(Debug)]
struct Schedule {
    /// Dernier passage chez l'Explorateur.
    last_run: Option<Instant>,
    /// Synchronisations demandées, pas avant ces instants (triés).
    wanted: Vec<Instant>,
    /// Prochaine vérification régulière.
    next_check: Instant,
}

impl Schedule {
    fn new(now: Instant) -> Self {
        Self {
            last_run: None,
            wanted: Vec::new(),
            next_check: now + ICON_CHECK,
        }
    }

    /// Synchronisation voulue à partir de `at`.
    fn want(&mut self, at: Instant) {
        let close = |t: &Instant| t.max(&at).duration_since(*t.min(&at)) < SAME_DEADLINE;
        if self.wanted.iter().any(close) {
            return;
        }
        self.wanted.push(at);
        self.wanted.sort();
    }

    /// Demande de synchronisation.
    fn request(&mut self, now: Instant) {
        self.want(now + GATHER);
    }

    /// Icône déplacée sur le bureau du système.
    fn moved(&mut self, now: Instant) {
        for delay in ICON_MOVE_CHECKS {
            self.want(now + delay);
        }
    }

    /// Premier instant où le travail permis est possible.
    fn earliest(&self) -> Option<Instant> {
        self.last_run.map(|t| t + MIN_GAP)
    }

    /// Quand réveiller le fil.
    fn next_wake(&self) -> Instant {
        let due = self
            .wanted
            .first()
            .map_or(self.next_check, |t| (*t).min(self.next_check));
        self.earliest().map_or(due, |e| due.max(e))
    }

    /// Travail à faire à `now`, s'il y en a (et le note comme fait).
    fn poll(&mut self, now: Instant) -> Option<Job> {
        if self.earliest().is_some_and(|e| now < e) {
            return None;
        }
        let job = if self.wanted.first().is_some_and(|t| *t <= now) {
            self.wanted.retain(|t| *t > now);
            Job::Sync
        } else if self.next_check <= now {
            Job::Check
        } else {
            return None;
        };
        self.last_run = Some(now);
        self.next_check = now + ICON_CHECK;
        Some(job)
    }
}

/// Fil des icônes rangées.
pub(super) struct IconSync {
    tx: Sender<Msg>,
}

impl IconSync {
    /// `boxed` : noms des éléments rangés au démarrage.
    pub(super) fn new(store: Store, boxed: Vec<String>) -> Self {
        let (tx, rx) = mpsc::channel::<Msg>();
        let spawned = std::thread::Builder::new()
            .name("tidy-icônes-rangées".into())
            .spawn(move || run(&store, &rx, boxed));
        if let Err(e) = spawned {
            log::warn!("fil des icônes rangées : {e}");
        }
        Self { tx }
    }

    /// Éléments rangés à jour (noms des boîtes) : synchroniser bientôt.
    pub(super) fn request(&self, boxed: Vec<String>) {
        let _ = self.tx.send(Msg::Boxed(boxed));
    }

    /// Synchroniser bientôt, sans changement des éléments rangés (l'Explorateur a pu
    /// réorganiser ses icônes).
    pub(super) fn resync(&self) {
        let _ = self.tx.send(Msg::Sync);
    }

    /// Éléments rendus au bureau en `at` : leurs icônes y reviendront. À envoyer avant
    /// la liste sans eux ([`Self::request`]).
    pub(super) fn return_at(&self, names: Vec<String>, at: Point) {
        let _ = self.tx.send(Msg::ReturnAt { names, at });
    }

    /// Vérifie peu après chaque déplacement d'icône sur le bureau du système.
    pub(super) fn watch_moves(&self) {
        let tx = std::sync::Mutex::new(self.tx.clone());
        let on_move: tidy_platform::Callback = Box::new(move || {
            if let Ok(tx) = tx.lock() {
                let _ = tx.send(Msg::Moved);
            }
        });
        let watching = tidy_platform::current().watch_desktop_icon_move(on_move);
        log::info!("icônes déplacées sur le bureau : {watching}");
    }
}

/// Boucle du fil : messages reçus jusqu'à la prochaine échéance, puis le travail dû.
fn run(store: &Store, rx: &Receiver<Msg>, mut boxed: Vec<String>) {
    let mut schedule = Schedule::new(Instant::now());
    loop {
        let now = Instant::now();
        if let Some(job) = schedule.poll(now) {
            let paths: Vec<PathBuf> = crate::icons::paths_of(&boxed);
            match job {
                Job::Sync => {
                    crate::icons::log_report(crate::icons::sync_paths(store, &paths, true), true)
                }
                Job::Check => crate::icons::log_check(crate::icons::check_paths(store, &paths)),
            }
            continue;
        }
        let wait = schedule.next_wake().saturating_duration_since(now);
        match rx.recv_timeout(wait) {
            Ok(msg) => {
                let now = Instant::now();
                match msg {
                    Msg::Boxed(list) => {
                        boxed = list;
                        schedule.request(now);
                    }
                    Msg::Sync => schedule.request(now),
                    Msg::Moved => schedule.moved(now),
                    // Tout de suite : la synchronisation demandée juste après (liste
                    // sans ces éléments) doit trouver leurs nouvelles places.
                    Msg::ReturnAt { names, at } => crate::icons::return_at(store, &names, at),
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    /// Travaux faits de `start` à `start + span`, en réveillant l'échéancier comme le
    /// fil (à chaque échéance), avec des demandes aux instants `requests`.
    fn simulate(span: Duration, requests: &[Duration], moves: &[Duration]) -> Vec<(Duration, Job)> {
        let start = Instant::now();
        let mut s = Schedule::new(start);
        let mut events: Vec<(Duration, bool)> = requests
            .iter()
            .map(|d| (*d, false))
            .chain(moves.iter().map(|d| (*d, true)))
            .collect();
        events.sort();
        let mut events = events.into_iter().peekable();
        let mut done = Vec::new();
        let mut now = start;
        while now <= start + span {
            while let Some(job) = s.poll(now) {
                done.push((now - start, job));
            }
            let wake = s.next_wake();
            match events.peek() {
                Some((at, moved)) if start + *at <= wake => {
                    now = now.max(start + *at);
                    if *moved {
                        s.moved(now);
                    } else {
                        s.request(now);
                    }
                    events.next();
                }
                _ => now = wake.max(now + ms(1)),
            }
        }
        done
    }

    #[test]
    fn a_burst_of_requests_makes_one_sync_per_second() {
        // Rafale d'événements de fichiers (OneDrive) : une demande toutes les 20 ms
        // pendant 3 s.
        let requests: Vec<Duration> = (0..150).map(|i| ms(i * 20)).collect();
        let done = simulate(Duration::from_secs(4), &requests, &[]);
        let syncs: Vec<Duration> = done
            .iter()
            .filter(|(_, j)| *j == Job::Sync)
            .map(|(t, _)| *t)
            .collect();
        assert!(syncs.len() <= 4, "{syncs:?}");
        assert!(syncs.len() >= 3, "{syncs:?}");
        for pair in done.windows(2) {
            assert!(pair[1].0 - pair[0].0 >= MIN_GAP, "{done:?}");
        }
        // La première arrive vite, regroupée.
        assert_eq!(syncs[0], GATHER);
    }

    #[test]
    fn without_requests_only_periodic_checks() {
        let done = simulate(Duration::from_secs(11), &[], &[]);
        assert_eq!(
            done,
            [(ICON_CHECK, Job::Check), (ICON_CHECK * 2, Job::Check)]
        );
    }

    #[test]
    fn a_sync_postpones_the_periodic_check() {
        let done = simulate(Duration::from_secs(6), &[ms(4000)], &[]);
        assert_eq!(done, [(ms(4150), Job::Sync)]);
    }

    #[test]
    fn an_icon_move_checks_twice() {
        let done = simulate(Duration::from_secs(3), &[], &[ms(100)]);
        assert_eq!(done, [(ms(400), Job::Sync), (ms(1400), Job::Sync)]);
        // Déplacements répétés : les échéances proches ne s'additionnent pas.
        let done = simulate(Duration::from_secs(4), &[], &[ms(100), ms(150), ms(200)]);
        assert!(done.len() <= 3, "{done:?}");
        for pair in done.windows(2) {
            assert!(pair[1].0 - pair[0].0 >= MIN_GAP, "{done:?}");
        }
    }

    #[test]
    fn close_deadlines_merge() {
        let now = Instant::now();
        let mut s = Schedule::new(now);
        s.request(now);
        s.request(now + ms(50));
        s.request(now + ms(100));
        assert_eq!(s.wanted.len(), 1);
        s.request(now + ms(500));
        assert_eq!(s.wanted.len(), 2);
    }
}
