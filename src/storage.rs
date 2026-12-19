//! Where notes live on disk and how they are written.
//!
//! Every save goes to a temporary file in the same folder, is flushed to disk, and then
//! replaces the note in one rename. A crash or power cut at any point leaves either the old
//! note or the new one, never an empty or half-written file. Saves run on their own thread so
//! typing never waits for the disk.

use std::collections::HashMap;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};
use std::time::{SystemTime, UNIX_EPOCH};

/// Folder that holds the notes. `STICKY_NOTE_DATA_DIR` overrides it (tests, measurements).
pub fn notes_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("STICKY_NOTE_DATA_DIR") {
        return PathBuf::from(dir);
    }
    dirs::data_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("sticky-note")
        .join("notes")
}

/// The note to open at launch: the most recently changed one, or a new file name.
pub fn pick_note(dir: &Path) -> PathBuf {
    let newest = fs::read_dir(dir).ok().and_then(|entries| {
        entries
            .filter_map(Result::ok)
            .filter(|e| e.path().extension().is_some_and(|ext| ext == "md"))
            .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
            .max_by_key(|(modified, _)| *modified)
            .map(|(_, path)| path)
    });
    newest.unwrap_or_else(|| new_note_path(dir))
}

/// A file name for a new note, from the current time. Nothing is written until it has text.
pub fn new_note_path(dir: &Path) -> PathBuf {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    dir.join(format!("{millis}.md"))
}

/// Reads a note and what its file held, for `Saver::track`. A missing file is an empty note.
/// A file that isn't valid UTF-8 is copied to `<name>.bak` before it is opened, so nothing in
/// it can be lost by the next save.
pub fn load(path: &Path) -> io::Result<(String, Expect)> {
    match fs::read(path) {
        Ok(bytes) => {
            let expect = Expect::Content(Fingerprint::of(&bytes));
            let text = match String::from_utf8(bytes) {
                Ok(text) => text,
                Err(err) => {
                    let backup = path.with_extension("md.bak");
                    fs::write(&backup, err.as_bytes())?;
                    String::from_utf8_lossy(err.as_bytes()).into_owned()
                }
            };
            Ok((text, expect))
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok((String::new(), Expect::Missing)),
        Err(err) => Err(err),
    }
}

/// Replaces `path` with `bytes` so that a crash leaves either the old or the new content.
/// Each write uses its own temporary file, so two writers never share one.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(dir)?;
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "note path has no file name"))?;
    let tmp = dir.join(format!(
        ".{}.{}-{}.tmp",
        name.to_string_lossy(),
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));

    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)?;
    let result = (|| {
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        rename_replacing(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
        return result;
    }
    // The note is already replaced; some filesystems (exFAT, network shares) can't sync a
    // folder, and that must not be reported as a failed save.
    let _ = sync_dir(dir);
    Ok(())
}

/// Identifies a file's content, to notice when it was changed somewhere else.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fingerprint {
    pub len: u64,
    pub hash: u32,
}

impl Fingerprint {
    /// FNV-1a over the bytes. The widget computes the same in QML.
    pub fn of(bytes: &[u8]) -> Self {
        let mut hash: u32 = 0x811c_9dc5;
        for &b in bytes {
            hash ^= b as u32;
            hash = hash.wrapping_mul(0x0100_0193);
        }
        Self {
            len: bytes.len() as u64,
            hash,
        }
    }
}

/// What a note's file is expected to hold before it is replaced.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Expect {
    /// Write without checking.
    Anything,
    /// The file didn't exist (a new note): replace it only if it is still missing or empty.
    Missing,
    /// The file held this when it was last read or written.
    Content(Fingerprint),
}

/// What a checked write did.
#[derive(Debug, PartialEq, Eq)]
pub enum Written {
    /// The note was replaced.
    Saved(Fingerprint),
    /// The file had been changed elsewhere, so it was left alone and the text went to a new
    /// file next to it.
    ConflictCopy(PathBuf, Fingerprint),
}

/// Replaces the note with `bytes` unless it was changed elsewhere since `expect`; then the
/// text goes to a conflict copy instead, so neither version is lost. Writers in the same
/// folder take turns through a lock file, so check and replace happen as one step.
pub fn write_checked(path: &Path, bytes: &[u8], expect: Expect) -> io::Result<Written> {
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(dir)?;
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join(".sticky-note.lock"))?;
    lock.lock()?;

    let on_disk = match fs::read(path) {
        Ok(current) => Some(Fingerprint::of(&current)),
        Err(err) if err.kind() == io::ErrorKind::NotFound => None,
        Err(err) => return Err(err),
    };
    let changed_elsewhere = match (expect, on_disk) {
        (Expect::Anything, _) | (_, None) => false,
        (Expect::Missing, Some(now)) => now.len > 0,
        (Expect::Content(was), Some(now)) => was != now,
    };
    let written = Fingerprint::of(bytes);
    if changed_elsewhere {
        let copy = conflict_path(path);
        write_atomic(&copy, bytes)?;
        return Ok(Written::ConflictCopy(copy, written));
    }
    write_atomic(path, bytes)?;
    Ok(Written::Saved(written))
}

/// `notes/1734.md` becomes `notes/1734 (conflict 1797700000000).md`, never an existing file.
fn conflict_path(path: &Path) -> PathBuf {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    (0..)
        .map(|n| match n {
            0 => path.with_file_name(format!("{stem} (conflict {millis}).md")),
            n => path.with_file_name(format!("{stem} (conflict {millis}-{n}).md")),
        })
        .find(|candidate| !candidate.exists())
        .expect("an unused name")
}

fn rename_replacing(from: &Path, to: &Path) -> io::Result<()> {
    // On Windows a virus scanner or indexer can hold the old file open for a moment.
    let mut attempt = 0;
    loop {
        match fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(_) if cfg!(windows) && attempt < 5 => {
                attempt += 1;
                thread::sleep(std::time::Duration::from_millis(20 * attempt));
            }
            Err(err) => return Err(err),
        }
    }
}

#[cfg(unix)]
fn sync_dir(dir: &Path) -> io::Result<()> {
    // Makes the rename itself survive a power cut.
    fs::File::open(dir)?.sync_all()
}

#[cfg(not(unix))]
fn sync_dir(_dir: &Path) -> io::Result<()> {
    Ok(())
}

/// What the save thread reports back after each write.
#[derive(Debug)]
pub struct SaveResult {
    pub path: PathBuf,
    pub revision: u64,
    /// Set when the note had changed elsewhere: the text was saved to this new file instead,
    /// and later saves of `path` go there too.
    pub conflict_copy: Option<PathBuf>,
    pub result: Result<(), String>,
}

enum Job {
    Track(PathBuf, Expect),
    Save {
        path: PathBuf,
        text: String,
        revision: u64,
    },
    Flush(Sender<Result<(), String>>),
}

/// Background thread that writes notes. Queued saves of the same note are merged, so only the
/// newest text is written.
pub struct Saver {
    tx: Option<Sender<Job>>,
    handle: Option<JoinHandle<()>>,
}

impl Saver {
    pub fn spawn(on_saved: impl Fn(SaveResult) + Send + 'static) -> Self {
        let (tx, rx) = mpsc::channel();
        let handle = thread::Builder::new()
            .name("note-saver".into())
            .spawn(move || run(rx, on_saved))
            .expect("could not start the save thread");
        Self {
            tx: Some(tx),
            handle: Some(handle),
        }
    }

    /// Records what the note's file held when it was opened, so a save never replaces a
    /// version written elsewhere (another window, another device's sync, an editor).
    pub fn track(&self, path: PathBuf, expect: Expect) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(Job::Track(path, expect));
        }
    }

    pub fn save(&self, path: PathBuf, text: String, revision: u64) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(Job::Save {
                path,
                text,
                revision,
            });
        }
    }

    /// Blocks until every save queued so far was tried. Returns the error of any note whose
    /// latest save failed, so quitting can refuse to throw that text away.
    pub fn flush(&self) -> Result<(), String> {
        let Some(tx) = &self.tx else { return Ok(()) };
        let (done_tx, done_rx) = mpsc::channel();
        if tx.send(Job::Flush(done_tx)).is_err() {
            return Err("the save thread stopped".into());
        }
        done_rx
            .recv()
            .unwrap_or_else(|_| Err("the save thread stopped".into()))
    }
}

impl Drop for Saver {
    fn drop(&mut self) {
        self.tx.take();
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn run(rx: Receiver<Job>, on_saved: impl Fn(SaveResult)) {
    let mut expect: HashMap<PathBuf, Expect> = HashMap::new();
    let mut redirect: HashMap<PathBuf, PathBuf> = HashMap::new();
    let mut failing: HashMap<PathBuf, String> = HashMap::new();
    while let Ok(first) = rx.recv() {
        let mut latest: HashMap<PathBuf, (String, u64)> = HashMap::new();
        let mut order: Vec<PathBuf> = Vec::new();
        let mut flushes = Vec::new();
        for job in std::iter::once(first).chain(rx.try_iter()) {
            match job {
                Job::Track(path, what) => {
                    expect.insert(path, what);
                }
                Job::Save {
                    path,
                    text,
                    revision,
                } => {
                    if !latest.contains_key(&path) {
                        order.push(path.clone());
                    }
                    latest.insert(path, (text, revision));
                }
                Job::Flush(done) => flushes.push(done),
            }
        }
        for path in order {
            let Some((text, revision)) = latest.remove(&path) else {
                continue;
            };
            let target = redirect.get(&path).cloned().unwrap_or_else(|| path.clone());
            let what = expect.get(&target).copied().unwrap_or(Expect::Anything);
            let mut conflict_copy = None;
            let result = match write_checked(&target, text.as_bytes(), what) {
                Ok(Written::Saved(fp)) => {
                    expect.insert(target, Expect::Content(fp));
                    Ok(())
                }
                Ok(Written::ConflictCopy(copy, fp)) => {
                    expect.insert(copy.clone(), Expect::Content(fp));
                    redirect.insert(path.clone(), copy.clone());
                    conflict_copy = Some(copy);
                    Ok(())
                }
                Err(err) => Err(err.to_string()),
            };
            match &result {
                Ok(()) => failing.remove(&path),
                Err(err) => failing.insert(path.clone(), err.clone()),
            };
            on_saved(SaveResult {
                path,
                revision,
                conflict_copy,
                result,
            });
        }
        for done in flushes {
            let _ = done.send(match failing.values().next() {
                Some(err) => Err(err.clone()),
                None => Ok(()),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "sticky-note-test-{name}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn atomic_write_creates_then_replaces_and_leaves_no_temp_file() {
        let dir = temp_dir("atomic");
        let path = dir.join("a.md");
        write_atomic(&path, b"first").unwrap();
        write_atomic(&path, b"second, longer").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "second, longer");
        let names: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, vec![std::ffi::OsString::from("a.md")]);
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_write_keeps_the_old_note() {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp_dir("failed");
        let path = dir.join("a.md");
        write_atomic(&path, b"keep me").unwrap();
        // A read-only folder makes creating the temporary file fail.
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o555)).unwrap();
        let result = write_atomic(&path, b"lost");
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(result.is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "keep me");
    }

    #[test]
    fn concurrent_writers_never_mix_their_text() {
        let dir = temp_dir("concurrent");
        let path = dir.join("a.md");
        let a = "A".repeat(90_000);
        let b = "b".repeat(30_000);
        for _ in 0..50 {
            let threads: Vec<_> = [a.clone(), b.clone()]
                .into_iter()
                .map(|text| {
                    let path = path.clone();
                    thread::spawn(move || write_checked(&path, text.as_bytes(), Expect::Anything))
                })
                .collect();
            for t in threads {
                t.join().unwrap().unwrap();
            }
            let now = fs::read_to_string(&path).unwrap();
            assert!(now == a || now == b, "mixed file of {} bytes", now.len());
        }
        let leftovers: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
    }

    #[test]
    fn a_note_changed_elsewhere_is_kept_and_the_text_goes_to_a_conflict_copy() {
        let dir = temp_dir("conflict");
        let path = dir.join("a.md");
        fs::write(&path, "opened").unwrap();
        let opened = Expect::Content(Fingerprint::of(b"opened"));
        fs::write(&path, "changed in another window").unwrap();

        let written = write_checked(&path, b"typed here", opened).unwrap();
        let Written::ConflictCopy(copy, _) = written else {
            panic!("expected a conflict copy, got {written:?}")
        };
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "changed in another window"
        );
        assert_eq!(fs::read_to_string(&copy).unwrap(), "typed here");
        assert!(
            copy.file_name()
                .unwrap()
                .to_string_lossy()
                .contains("conflict")
        );

        // Unchanged since it was opened: replaced normally.
        let now = Expect::Content(Fingerprint::of(b"changed in another window"));
        assert!(matches!(
            write_checked(&path, b"next", now).unwrap(),
            Written::Saved(_)
        ));
        assert_eq!(fs::read_to_string(&path).unwrap(), "next");
    }

    #[test]
    fn a_new_note_never_replaces_a_file_someone_else_created() {
        let dir = temp_dir("new-conflict");
        let path = dir.join("a.md");
        assert!(matches!(
            write_checked(&path, b"mine", Expect::Missing).unwrap(),
            Written::Saved(_)
        ));
        let other = dir.join("b.md");
        fs::write(&other, "theirs").unwrap();
        assert!(matches!(
            write_checked(&other, b"mine", Expect::Missing).unwrap(),
            Written::ConflictCopy(..)
        ));
        assert_eq!(fs::read_to_string(&other).unwrap(), "theirs");
    }

    #[test]
    fn saver_redirects_to_the_conflict_copy_and_flush_reports_failures() {
        let dir = temp_dir("saver-conflict");
        let path = dir.join("a.md");
        fs::write(&path, "opened").unwrap();
        let results = Arc::new(Mutex::new(Vec::new()));
        let seen = results.clone();
        let saver = Saver::spawn(move |r| seen.lock().unwrap().push(r));
        saver.track(path.clone(), Expect::Content(Fingerprint::of(b"opened")));
        fs::write(&path, "changed elsewhere").unwrap();
        saver.save(path.clone(), "mine 1".into(), 1);
        assert_eq!(saver.flush(), Ok(()));
        saver.save(path.clone(), "mine 2".into(), 2);
        assert_eq!(saver.flush(), Ok(()));
        let copy = results.lock().unwrap()[0].conflict_copy.clone().unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "changed elsewhere");
        assert_eq!(fs::read_to_string(&copy).unwrap(), "mine 2");

        // A save that fails makes flush report it, until a later save works.
        let blocked = dir.join("blocked.md");
        fs::create_dir(&blocked).unwrap();
        saver.save(blocked.clone(), "x".into(), 1);
        assert!(saver.flush().is_err());
        fs::remove_dir(&blocked).unwrap();
        saver.save(blocked.clone(), "x".into(), 2);
        assert_eq!(saver.flush(), Ok(()));
    }

    #[test]
    fn missing_note_loads_as_empty() {
        let dir = temp_dir("missing");
        assert_eq!(
            load(&dir.join("none.md")).unwrap(),
            (String::new(), Expect::Missing)
        );
    }

    #[test]
    fn invalid_utf8_is_backed_up_before_opening() {
        let dir = temp_dir("utf8");
        let path = dir.join("a.md");
        fs::write(&path, b"ok \xff bytes").unwrap();
        let text = load(&path).map(|(t, _)| t).unwrap();
        assert!(text.starts_with("ok "));
        assert_eq!(fs::read(dir.join("a.md.bak")).unwrap(), b"ok \xff bytes");
    }

    #[test]
    fn opens_the_most_recently_changed_note() {
        let dir = temp_dir("pick");
        fs::write(dir.join("old.md"), "old").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        fs::write(dir.join("new.md"), "new").unwrap();
        fs::write(dir.join("ignored.txt"), "x").unwrap();
        assert_eq!(pick_note(&dir), dir.join("new.md"));
    }

    #[test]
    fn empty_folder_gets_a_new_md_name() {
        let dir = temp_dir("empty");
        let path = pick_note(&dir);
        assert_eq!(path.extension().unwrap(), "md");
        assert!(!path.exists());
    }

    #[test]
    fn saver_writes_newest_text_and_flush_waits_for_it() {
        let dir = temp_dir("saver");
        let path = dir.join("a.md");
        let results = Arc::new(Mutex::new(Vec::new()));
        let sink = results.clone();
        let saver = Saver::spawn(move |r| sink.lock().unwrap().push(r));
        for revision in 1..=50 {
            saver.save(path.clone(), format!("text {revision}"), revision);
        }
        saver.flush().unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "text 50");
        let results = results.lock().unwrap();
        assert!(results.iter().all(|r| r.result.is_ok()));
        assert_eq!(results.last().unwrap().revision, 50);
    }
}
