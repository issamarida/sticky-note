//! `sticky-note widget …`: the storage side of the KDE Plasma widget.
//!
//! A Plasma widget written in QML can't write files itself, so it runs this program for every
//! read and save. That keeps one crash-safe save path (`storage::write_atomic`) for the app and
//! the widget. Text crosses the command line percent-encoded (`encodeURIComponent` on the QML
//! side), so quotes, newlines and any language survive the shell. One argument is capped at
//! 128 KiB on Linux, so a long note arrives in numbered parts that are joined before the note is
//! replaced.
//!
//! Commands, each exiting 0 on success and printing the reason on stderr otherwise:
//! - `widget new`: makes an empty note for a new widget and prints its path.
//! - `widget read <path>`: prints the note, percent-encoded.
//! - `widget write <path> <part> <parts> <encoded>`: saves part `part` of `parts` (counted from 0);
//!   the note is replaced once the last part arrives.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use crate::storage;

/// Runs a widget command and returns the process exit code.
pub fn run(args: &[String]) -> i32 {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let result = match args.as_slice() {
        ["new"] => new_note(&storage::notes_dir()).map(|path| println!("{}", path.display())),
        ["read", path] => read(Path::new(path)).map(|text| print!("{text}")),
        ["write", path, part, parts, encoded] => match (part.parse(), parts.parse()) {
            (Ok(part), Ok(parts)) => write_part(Path::new(path), part, parts, encoded),
            _ => Err(invalid("part numbers must be whole numbers")),
        },
        _ => Err(invalid(
            "usage: sticky-note widget new | read <path> | write <path> <part> <parts> <text>",
        )),
    };
    match result {
        Ok(()) => 0,
        Err(err) => {
            eprintln!("{err}");
            1
        }
    }
}

/// Creates an empty note under `<notes>/widgets/` and returns its path. The file exists from the
/// start so the widget's saved setting always points at a real note.
fn new_note(notes: &Path) -> io::Result<PathBuf> {
    let dir = notes.join("widgets");
    fs::create_dir_all(&dir)?;
    let base = storage::new_note_path(&dir);
    let stem = base.file_stem().unwrap_or_default().to_string_lossy();
    for n in 0.. {
        let path = match n {
            0 => base.clone(),
            n => dir.join(format!("{stem}-{n}.md")),
        };
        // create_new: two widgets added in the same millisecond never share a note.
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(_) => return Ok(path),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err),
        }
    }
    unreachable!()
}

fn read(path: &Path) -> io::Result<String> {
    check_note_path(path)?;
    Ok(encode(&storage::load_text(path)?))
}

fn write_part(path: &Path, part: usize, parts: usize, encoded: &str) -> io::Result<()> {
    check_note_path(path)?;
    if parts == 0 || part >= parts {
        return Err(invalid("part is out of range"));
    }
    let bytes = decode(encoded)?;
    if parts == 1 {
        return save(path, bytes);
    }

    let staging = staging_path(path);
    let mut file = OpenOptions::new()
        .create(true)
        .write(true)
        .append(part > 0)
        .truncate(part == 0)
        .open(&staging)?;
    file.write_all(&bytes)?;
    drop(file);
    if part + 1 < parts {
        return Ok(());
    }
    let all = fs::read(&staging)?;
    let result = save(path, all);
    let _ = fs::remove_file(&staging);
    result
}

/// Replaces the note, refusing anything that isn't valid text so a garbled save can't replace it.
fn save(path: &Path, bytes: Vec<u8>) -> io::Result<()> {
    let text = String::from_utf8(bytes).map_err(|_| invalid("the text arrived garbled"))?;
    storage::write_atomic(path, text.as_bytes())
}

fn staging_path(path: &Path) -> PathBuf {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    path.with_file_name(format!(".{name}.parts"))
}

/// Only Markdown notes: a mistyped path can't overwrite some other file.
fn check_note_path(path: &Path) -> io::Result<()> {
    if path.extension().is_some_and(|ext| ext == "md") {
        Ok(())
    } else {
        Err(invalid("not a note: the path must end in .md"))
    }
}

/// Percent-encodes everything except printable ASCII, so the output has no whitespace or
/// control characters and `decodeURIComponent` restores it exactly.
fn encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for &byte in text.as_bytes() {
        if byte.is_ascii_graphic() && byte != b'%' {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn decode(encoded: &str) -> io::Result<Vec<u8>> {
    let bytes = encoded.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = bytes
                .get(i + 1..i + 3)
                .and_then(|h| std::str::from_utf8(h).ok())
                .and_then(|h| u8::from_str_radix(h, 16).ok())
                .ok_or_else(|| invalid("the text arrived garbled"))?;
            out.push(hex);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    Ok(out)
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sticky-widget-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    const SAMPLE: &str = "Shopping: eggs, 'milk' & \"bread\"\n\t100% done ✓ 🙂 مرحبا\r\n";

    #[test]
    fn encoding_round_trips_and_has_no_whitespace() {
        let encoded = encode(SAMPLE);
        assert!(!encoded.chars().any(char::is_whitespace));
        assert_eq!(decode(&encoded).unwrap(), SAMPLE.as_bytes());
    }

    #[test]
    fn decodes_what_encode_uri_component_produces() {
        // encodeURIComponent("a b'ç") with ' replaced by %27, as the widget sends it.
        assert_eq!(decode("a%20b%27%C3%A7").unwrap(), "a b'ç".as_bytes());
    }

    #[test]
    fn bad_escapes_are_refused() {
        assert!(decode("50%").is_err());
        assert!(decode("%zz").is_err());
    }

    #[test]
    fn new_note_is_an_empty_file_in_the_widgets_folder() {
        let dir = temp_dir("new");
        let path = new_note(&dir).unwrap();
        assert_eq!(path.parent().unwrap(), dir.join("widgets"));
        assert_eq!(fs::read(&path).unwrap(), b"");
    }

    #[test]
    fn single_part_write_then_read() {
        let dir = temp_dir("single");
        let path = dir.join("n.md");
        write_part(&path, 0, 1, &encode(SAMPLE)).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), SAMPLE);
        assert_eq!(decode(&read(&path).unwrap()).unwrap(), SAMPLE.as_bytes());
    }

    #[test]
    fn multi_part_write_replaces_the_note_only_at_the_end() {
        let dir = temp_dir("parts");
        let path = dir.join("n.md");
        fs::write(&path, "old").unwrap();
        // Split mid-character: parts carry bytes and are joined before the UTF-8 check.
        let encoded = encode("héllo wörld");
        let (a, b) = encoded.split_at(encoded.find("%B6").unwrap());
        write_part(&path, 0, 2, a).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "old");
        write_part(&path, 1, 2, b).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "héllo wörld");
        assert!(!staging_path(&path).exists());
    }

    #[test]
    fn garbled_text_keeps_the_old_note() {
        let dir = temp_dir("garbled");
        let path = dir.join("n.md");
        fs::write(&path, "keep me").unwrap();
        assert!(write_part(&path, 0, 1, "%FF%FE").is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "keep me");
    }

    #[test]
    fn refuses_paths_that_are_not_notes() {
        let dir = temp_dir("paths");
        let other = dir.join("config.toml");
        fs::write(&other, "x").unwrap();
        assert!(write_part(&other, 0, 1, "y").is_err());
        assert!(read(&other).is_err());
        assert_eq!(fs::read_to_string(&other).unwrap(), "x");
    }
}
