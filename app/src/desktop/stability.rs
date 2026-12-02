//! Garde-fous de stabilité du bureau : images lentes notées au journal, changements de
//! fichiers qui méritent une synchronisation des icônes, signal « bureau prêt » répété
//! jusqu'à ce que l'agent le reçoive.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use tidy_core::Store;
use tidy_core::rules::ItemInfo;

use crate::ipc::{self, Request, Response};

/// Au-delà, une image (passage dans `logic` puis `ui`) est notée comme lente.
pub(super) const SLOW_FRAME: Duration = Duration::from_millis(200);
/// Au plus une ligne « image lente » par intervalle.
const SLOW_LOG_EVERY: Duration = Duration::from_secs(10);

/// Images lentes : notées au journal (avertissement), sans le noyer.
#[derive(Debug, Default)]
pub(super) struct SlowFrames {
    last_log: Option<Instant>,
    /// Dernière action ou dernier événement traité (nom court).
    pub last_work: String,
}

impl SlowFrames {
    /// L'image de durée `took`, finie à `now`, doit-elle être notée ?
    fn should_log(&mut self, took: Duration, now: Instant) -> bool {
        if took < SLOW_FRAME {
            return false;
        }
        if self
            .last_log
            .is_some_and(|t| now.saturating_duration_since(t) < SLOW_LOG_EVERY)
        {
            return false;
        }
        self.last_log = Some(now);
        true
    }

    /// Note `what` (« image », « événements »…) s'il a pris `took`.
    pub(super) fn note(&mut self, what: &str, took: Duration) {
        if self.should_log(took, Instant::now()) {
            let last = if self.last_work.is_empty() {
                "aucune"
            } else {
                &self.last_work
            };
            log::warn!(
                "bureau lent ({what}) : {} ms (dernière action traitée : {last})",
                took.as_millis()
            );
        }
    }

    /// Retient la dernière action ou le dernier événement traité, d'après son `Debug`.
    pub(super) fn worked_on(&mut self, value: &impl std::fmt::Debug) {
        self.last_work = kind_of(value);
    }
}

/// Nom court d'une action ou d'un événement d'après son `Debug` : la variante seule,
/// sans les noms de fichiers. Le formatage s'arrête au premier détail : un gros état
/// (disposition restaurée) n'est jamais mis en forme en entier.
fn kind_of(value: &impl std::fmt::Debug) -> String {
    struct Head(String);
    impl std::fmt::Write for Head {
        fn write_str(&mut self, s: &str) -> std::fmt::Result {
            match s.find(['{', '(', ' ']) {
                Some(i) => {
                    self.0.push_str(&s[..i]);
                    Err(std::fmt::Error)
                }
                None if self.0.len() + s.len() > 64 => Err(std::fmt::Error),
                None => {
                    self.0.push_str(s);
                    Ok(())
                }
            }
        }
    }
    let mut head = Head(String::new());
    let _ = std::fmt::write(&mut head, format_args!("{value:?}"));
    head.0
}

/// Les fichiers du bureau sont passés de `old` à `new` : faut-il resynchroniser les
/// icônes rangées ? Oui si un élément est apparu (l'Explorateur réorganise parfois
/// ses icônes à l'arrivée d'un élément), ou si un élément rangé a disparu. Le reste
/// (fichiers modifiés par OneDrive, éléments hors boîte supprimés) attend la
/// vérification régulière.
pub(super) fn files_need_icon_sync(
    old: &HashMap<String, ItemInfo>,
    new: &HashMap<String, ItemInfo>,
    boxed: &HashSet<&str>,
) -> bool {
    let appeared = new.keys().any(|name| !old.contains_key(name));
    let boxed_gone = old
        .keys()
        .any(|name| !new.contains_key(name) && boxed.contains(name.as_str()));
    appeared || boxed_gone
}

/// Essais de « bureau prêt » au plus, à cet intervalle.
const READY_TRIES: u32 = 10;
const READY_RETRY: Duration = Duration::from_secs(1);

/// Signale à l'agent que les boîtes sont posées, sur un fil à part, en réessayant
/// jusqu'à ce qu'il réponde (l'agent peut être occupé au démarrage).
pub(super) fn send_ready(store: Store) {
    let spawned = std::thread::Builder::new()
        .name("tidy-bureau-prêt".into())
        .spawn(move || {
            let sent = retry(READY_TRIES, READY_RETRY, |n| {
                match ipc::request(&store, &Request::DesktopReady) {
                    Ok(Response::Error { message }) => {
                        log::debug!("bureau prêt (essai {n}) : {message}");
                        false
                    }
                    Ok(_) => true,
                    Err(e) => {
                        log::debug!("bureau prêt (essai {n}) : {e:#}");
                        false
                    }
                }
            });
            if !sent {
                log::warn!("l'agent n'a pas reçu « bureau prêt » après {READY_TRIES} essais");
            }
        });
    if let Err(e) = spawned {
        log::warn!("fil « bureau prêt » : {e}");
    }
}

/// Appelle `attempt` (numéro d'essai, à partir de 1) jusqu'à `tries` fois, `pause`
/// entre deux, tant qu'il échoue. `true` : réussi.
fn retry(tries: u32, pause: Duration, mut attempt: impl FnMut(u32) -> bool) -> bool {
    for n in 1..=tries {
        if attempt(n) {
            return true;
        }
        if n < tries {
            std::thread::sleep(pause);
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use tidy_core::category::Category;

    #[test]
    fn slow_frames_are_logged_at_most_every_ten_seconds() {
        let mut slow = SlowFrames::default();
        let t0 = Instant::now();
        let at = |s: u64| t0 + Duration::from_secs(s);
        assert!(!slow.should_log(Duration::from_millis(150), at(0)));
        assert!(slow.should_log(Duration::from_millis(250), at(0)));
        assert!(!slow.should_log(Duration::from_secs(2), at(5)));
        assert!(slow.should_log(Duration::from_millis(201), at(10)));
    }

    #[test]
    fn work_is_named_without_its_details() {
        #[allow(dead_code)]
        #[derive(Debug)]
        enum Work {
            Open { names: Vec<String> },
            FilesChanged,
            Vault(u8),
        }
        let open = Work::Open {
            names: vec!["secret.pdf".into()],
        };
        assert_eq!(kind_of(&open), "Open");
        assert_eq!(kind_of(&Work::FilesChanged), "FilesChanged");
        assert_eq!(kind_of(&Work::Vault(1)), "Vault");
        let mut slow = SlowFrames::default();
        slow.worked_on(&Some(3));
        assert_eq!(slow.last_work, "Some");
    }

    fn files(names: &[&str]) -> HashMap<String, ItemInfo> {
        names
            .iter()
            .map(|n| {
                (
                    (*n).to_owned(),
                    ItemInfo {
                        name: (*n).to_owned(),
                        is_dir: false,
                        category: Category::Other,
                        size: 0,
                        modified: None,
                        uti: None,
                    },
                )
            })
            .collect()
    }

    #[test]
    fn only_new_or_boxed_items_ask_for_an_icon_sync() {
        let boxed: HashSet<&str> = ["rangé.pdf"].into();
        let before = files(&["rangé.pdf", "libre.txt"]);
        // Rien de changé, ou seulement le contenu (OneDrive) : rien.
        assert!(!files_need_icon_sync(&before, &before, &boxed));
        // Élément hors boîte disparu : rien.
        assert!(!files_need_icon_sync(
            &before,
            &files(&["rangé.pdf"]),
            &boxed
        ));
        // Élément rangé disparu, ou nouvel élément : synchroniser.
        assert!(files_need_icon_sync(
            &before,
            &files(&["libre.txt"]),
            &boxed
        ));
        assert!(files_need_icon_sync(
            &before,
            &files(&["rangé.pdf", "libre.txt", "nouveau.png"]),
            &boxed
        ));
    }

    #[test]
    fn retry_stops_at_the_first_success() {
        let mut calls = 0;
        assert!(retry(10, Duration::ZERO, |n| {
            calls += 1;
            n == 3
        }));
        assert_eq!(calls, 3);
        let mut calls = 0;
        assert!(!retry(4, Duration::ZERO, |_| {
            calls += 1;
            false
        }));
        assert_eq!(calls, 4);
    }
}
