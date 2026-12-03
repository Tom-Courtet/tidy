//! Journaux : console et fichier `logs/<rôle>.log.AAAA-MM-JJ` dans le dossier de
//! données, un fichier par jour (UTC), [`KEEP_DAYS`] jours gardés.
//!
//! Niveau : `TIDY_LOG` (`error`, `warn`, `info`, `debug`, `trace`), `info` par défaut.
//! Les messages de la crate `log` (egui, winit…) passent aussi par ici.
//!
//! Dans le fichier ([`FileWriter`]) : un message répété à l'identique n'est écrit
//! qu'une fois, suivi du nombre de répétitions ; un fichier ne dépasse pas
//! [`MAX_FILE_BYTES`] par jour (« journal tronqué » noté, la suite reprend le
//! lendemain).
//!
//! Plantages : [`install_crash_hook`] écrit, **sans attendre** le fil des journaux
//! (l'exécutable s'arrête aussitôt après une panique en release),
//! `logs/crash-<rôle>-<horodatage>.txt` avec le message, l'emplacement et la pile
//! d'appels ; [`MAX_CRASH_REPORTS`] rapports gardés.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use tidy_core::Store;
use tracing::level_filters::LevelFilter;
use tracing_appender::non_blocking::WorkerGuard;
use tracing_subscriber::fmt::writer::MakeWriterExt;

const KEEP_DAYS: usize = 14;
/// Taille maximale d'un fichier de journal (un jour, un rôle).
const MAX_FILE_BYTES: u64 = 20 * 1024 * 1024;
/// Rapports de plantage gardés (tous rôles confondus).
const MAX_CRASH_REPORTS: usize = 10;
/// Répétitions d'un même message au-delà desquelles leur nombre est noté sans
/// attendre un autre message.
const MAX_REPEATS: usize = 1000;
/// Même chose, au bout de ce temps.
const REPEAT_REPORT_EVERY: Duration = Duration::from_secs(600);

/// Installe les journaux ; garder la valeur rendue jusqu'à la fin du processus (elle
/// vide le tampon du fichier en disparaissant).
pub fn init(store: &Store, role: &str) -> Option<WorkerGuard> {
    let level = std::env::var("TIDY_LOG")
        .ok()
        .and_then(|v| v.parse::<LevelFilter>().ok())
        .unwrap_or(LevelFilter::INFO);
    let dir = store.logs_dir();
    let _ = std::fs::create_dir_all(&dir);
    let prefix = format!("{role}.log");
    let file = tracing_appender::rolling::Builder::new()
        .rotation(tracing_appender::rolling::Rotation::DAILY)
        .filename_prefix(&prefix)
        .max_log_files(KEEP_DAYS)
        .build(&dir);
    let (writer, guard) = match file {
        Ok(appender) => {
            let capped = FileWriter::new(appender, dir.join(&prefix), MAX_FILE_BYTES);
            let (nb, guard) = tracing_appender::non_blocking(capped);
            (Some(nb), Some(guard))
        }
        Err(e) => {
            eprintln!("journal sur disque impossible : {e}");
            (None, None)
        }
    };
    let builder = tracing_subscriber::fmt()
        .with_max_level(level)
        .with_target(false)
        .with_ansi(false);
    let result = match writer {
        Some(file) => builder.with_writer(std::io::stderr.and(file)).try_init(),
        None => builder.with_writer(std::io::stderr).try_init(),
    };
    if let Err(e) = result {
        eprintln!("journaux déjà installés : {e}");
    }
    guard
}

// ---------------------------------------------------------------------------
// Fichier du jour : messages répétés regroupés, taille plafonnée
// ---------------------------------------------------------------------------

/// Écrivain du fichier de journal, placé devant le fichier tournant de
/// `tracing-appender` (sur le fil des journaux).
struct FileWriter<W: Write> {
    inner: W,
    /// Chemin du fichier sans la date (`logs/agent.log`) : le fichier du jour est
    /// `<chemin>.AAAA-MM-JJ`.
    base: PathBuf,
    max: u64,
    /// Jour (UTC) du fichier en cours.
    day: Option<String>,
    written: u64,
    truncated: bool,
    /// Dernier message écrit, sans son horodatage.
    last: Option<String>,
    /// Répétitions de `last` pas encore notées, et depuis quand.
    repeats: usize,
    repeats_since: Option<Instant>,
}

impl<W: Write> FileWriter<W> {
    fn new(inner: W, base: PathBuf, max: u64) -> Self {
        Self {
            inner,
            base,
            max,
            day: None,
            written: 0,
            truncated: false,
            last: None,
            repeats: 0,
            repeats_since: None,
        }
    }

    /// Nouveau jour : le fichier tournant change, sa taille repart de ce qu'il
    /// contient déjà (l'agent a pu être relancé dans la journée).
    fn check_day(&mut self, today: String) {
        if self.day.as_deref() == Some(today.as_str()) {
            return;
        }
        let mut name = self.base.as_os_str().to_owned();
        name.push(format!(".{today}"));
        self.written = std::fs::metadata(PathBuf::from(name)).map_or(0, |m| m.len());
        self.truncated = false;
        self.day = Some(today);
    }

    /// Note les répétitions en attente.
    fn flush_repeats(&mut self, stamp: &str) -> std::io::Result<()> {
        if self.repeats == 0 {
            return Ok(());
        }
        let line = format!(
            "{stamp}  INFO (message précédent répété {} fois)\n",
            self.repeats
        );
        self.repeats = 0;
        self.repeats_since = None;
        self.emit(line.as_bytes(), stamp)
    }

    /// Écrit une ligne, dans la limite de taille du jour.
    fn emit(&mut self, line: &[u8], stamp: &str) -> std::io::Result<()> {
        if self.truncated {
            return Ok(());
        }
        if self.written + line.len() as u64 > self.max {
            self.truncated = true;
            let note = format!(
                "{stamp}  WARN journal tronqué : plus de {} Mo aujourd'hui, la suite reprend demain\n",
                self.max / (1024 * 1024)
            );
            self.inner.write_all(note.as_bytes())?;
            self.written += note.len() as u64;
            return Ok(());
        }
        self.inner.write_all(line)?;
        self.written += line.len() as u64;
        Ok(())
    }

    /// Une ligne du journal (`<horodatage> <niveau> <message>`).
    fn line(&mut self, line: &[u8], today: String) -> std::io::Result<()> {
        let text = String::from_utf8_lossy(line);
        let (stamp, body) = text.split_once(' ').unwrap_or(("", &text));
        let (stamp, body) = (stamp.to_owned(), body.trim().to_owned());
        if self.day.as_deref() != Some(today.as_str()) {
            self.flush_repeats(&stamp)?;
            self.check_day(today);
        }
        if !body.is_empty() && self.last.as_deref() == Some(body.as_str()) {
            self.repeats += 1;
            let since = *self.repeats_since.get_or_insert_with(Instant::now);
            if self.repeats >= MAX_REPEATS || since.elapsed() >= REPEAT_REPORT_EVERY {
                self.flush_repeats(&stamp)?;
            }
            return Ok(());
        }
        self.flush_repeats(&stamp)?;
        self.last = Some(body);
        self.emit(line, &stamp)
    }

    fn write_lines(&mut self, buf: &[u8], today: String) -> std::io::Result<()> {
        for line in buf.split_inclusive(|b| *b == b'\n') {
            self.line(line, today.clone())?;
        }
        Ok(())
    }
}

/// Jour UTC courant (`AAAA-MM-JJ`), celui des noms de fichier de `tracing-appender`.
fn today_utc() -> String {
    jiff::Timestamp::now().strftime("%Y-%m-%d").to_string()
}

impl<W: Write> Write for FileWriter<W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.write_lines(buf, today_utc())?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

// ---------------------------------------------------------------------------
// Plantages
// ---------------------------------------------------------------------------

/// Installe le crochet de panique : rapport écrit sur le disque tout de suite, puis
/// le crochet précédent (message sur la console). À appeler au tout début de `main`.
pub fn install_crash_hook(logs_dir: PathBuf, role: &'static str) {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let message = info
            .payload()
            .downcast_ref::<&str>()
            .map(|s| (*s).to_owned())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "(message illisible)".to_owned());
        let location = info
            .location()
            .map_or_else(|| "inconnu".to_owned(), ToString::to_string);
        let backtrace = std::backtrace::Backtrace::force_capture();
        if let Some(path) = write_crash_report(&logs_dir, role, &message, &location, &backtrace) {
            // Peut ne jamais atteindre le fichier (fil des journaux), d'où le rapport.
            log::error!(
                "plantage : {message} ({location}) ; rapport : {}",
                path.display()
            );
        }
        previous(info);
    }));
}

/// Écrit le rapport d'un plantage (synchrone) et garde les [`MAX_CRASH_REPORTS`] plus
/// récents. Rend son chemin.
fn write_crash_report(
    dir: &Path,
    role: &str,
    message: &str,
    location: &str,
    backtrace: &dyn std::fmt::Display,
) -> Option<PathBuf> {
    let now = jiff::Timestamp::now();
    let stamp = now.strftime("%Y%m%d-%H%M%S").to_string();
    let millis = now.subsec_millisecond();
    let pid = std::process::id();
    let path = dir.join(format!("crash-{role}-{stamp}-{millis:03}-{pid}.txt"));
    let thread = std::thread::current();
    let text = format!(
        "Tidy {version} — plantage du processus « {role} » (pid {pid})\n\
         Date (UTC) : {now}\n\
         Fil : {thread}\n\
         Message : {message}\n\
         Emplacement : {location}\n\n\
         Pile d'appels :\n{backtrace}\n",
        version = env!("CARGO_PKG_VERSION"),
        thread = thread.name().unwrap_or("(sans nom)"),
    );
    let _ = std::fs::create_dir_all(dir);
    let written = std::fs::File::create(&path).and_then(|mut f| {
        f.write_all(text.as_bytes())?;
        f.sync_all()
    });
    if let Err(e) = written {
        eprintln!("rapport de plantage impossible ({}) : {e}", path.display());
        return None;
    }
    prune_crash_reports(dir, MAX_CRASH_REPORTS);
    Some(path)
}

/// Garde les `keep` rapports de plantage les plus récents.
fn prune_crash_reports(dir: &Path, keep: usize) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut reports: Vec<(std::time::SystemTime, PathBuf)> = entries
        .flatten()
        .filter(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            name.starts_with("crash-") && name.ends_with(".txt")
        })
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    if reports.len() <= keep {
        return;
    }
    reports.sort();
    for (_, old) in &reports[..reports.len() - keep] {
        let _ = std::fs::remove_file(old);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(out: &[u8]) -> Vec<String> {
        String::from_utf8_lossy(out)
            .lines()
            .map(str::to_owned)
            .collect()
    }

    #[test]
    fn repeated_messages_are_grouped() {
        let dir = tempfile::tempdir().unwrap();
        let mut w = FileWriter::new(Vec::new(), dir.path().join("agent.log"), 1 << 20);
        for i in 0..4 {
            w.write_lines(format!("t{i}  INFO pareil\n").as_bytes(), "j1".into())
                .unwrap();
        }
        w.write_lines(b"t5  WARN autre\n", "j1".into()).unwrap();
        assert_eq!(
            lines(&w.inner),
            [
                "t0  INFO pareil",
                "t5  INFO (message précédent répété 3 fois)",
                "t5  WARN autre"
            ]
        );
    }

    #[test]
    fn files_are_capped_per_day() {
        let dir = tempfile::tempdir().unwrap();
        let mut w = FileWriter::new(Vec::new(), dir.path().join("agent.log"), 60);
        for i in 0..10 {
            w.write_lines(format!("t{i}  INFO message {i}\n").as_bytes(), "j1".into())
                .unwrap();
        }
        let out = lines(&w.inner);
        assert_eq!(out.len(), 4, "{out:?}");
        assert!(out[3].contains("journal tronqué"));
        // Le lendemain, l'écriture reprend.
        w.write_lines(b"t11  INFO demain\n", "j2".into()).unwrap();
        assert_eq!(lines(&w.inner).last().unwrap(), "t11  INFO demain");
    }

    /// La taille déjà écrite dans le fichier du jour compte (agent relancé).
    #[test]
    fn existing_file_size_counts() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("agent.log.j1"), vec![b'x'; 50]).unwrap();
        let mut w = FileWriter::new(Vec::new(), dir.path().join("agent.log"), 60);
        w.write_lines(b"t0  INFO un message un peu long\n", "j1".into())
            .unwrap();
        assert!(lines(&w.inner)[0].contains("journal tronqué"));
    }

    #[test]
    fn crash_reports_are_written_and_capped() {
        let dir = tempfile::tempdir().unwrap();
        for i in 0..(MAX_CRASH_REPORTS + 3) {
            let path = write_crash_report(
                dir.path(),
                "agent",
                &format!("boum {i}"),
                "ici:1:2",
                &"pile",
            )
            .unwrap();
            let text = std::fs::read_to_string(&path).unwrap();
            assert!(text.contains(&format!("boum {i}")));
            assert!(text.contains("ici:1:2"));
            std::thread::sleep(Duration::from_millis(5));
        }
        std::fs::write(dir.path().join("agent.log.j1"), b"x").unwrap();
        let reports = std::fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with("crash-"))
            .count();
        assert_eq!(reports, MAX_CRASH_REPORTS);
        assert!(dir.path().join("agent.log.j1").exists());
    }
}
