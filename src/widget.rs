//! `sticky-note widget …`: the storage side of the KDE Plasma widget.
//!
//! A Plasma widget written in QML can't write files itself, so it runs this program for every
//! read and save. That keeps one crash-safe save path (`storage::write_atomic`) for the app and
//! the widget. Text crosses the command line percent-encoded (`encodeURIComponent` on the QML
//! side), so quotes, newlines and any language survive the shell. One argument is capped at
//! 128 KiB on Linux, so a long note arrives in numbered parts that are joined before the note is
//! replaced.
//!
//! Every save says what the widget last saw in the file (`<len>:<hash>`, a fingerprint), so a
//! save never replaces a version written elsewhere: that one is kept, and the widget's text goes
//! to a conflict copy instead.
//!
//! Commands, each exiting 0 on success and printing the reason on stderr otherwise:
//! - `widget new`: makes an empty note for a new widget and prints its path.
//! - `widget read <path>`: prints `<fingerprint> <text, percent-encoded>`. A missing file is an
//!   error, never an empty note, so a moved or unmounted note can't blank the widget.
//! - `widget write <path> <fingerprint|any> <part> <parts> <encoded>`: saves part `part` of
//!   `parts` (counted from 0). After the last part it prints `saved <fingerprint>`, or
//!   `conflict <fingerprint> <path of the copy>` when the file had changed elsewhere.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use crate::storage::{self, Expect, Fingerprint, Written};

/// Runs a widget command and returns the process exit code.
pub fn run(args: &[String]) -> i32 {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let result = match args.as_slice() {
        ["new"] => new_note(&storage::notes_dir()).map(|path| println!("{}", path.display())),
        ["read", path] => read(Path::new(path)).map(|out| print!("{out}")),
        ["write", path, expect, part, parts, encoded] => {
            match (parse_expect(expect), part.parse(), parts.parse()) {
                (Some(expect), Ok(part), Ok(parts)) => {
                    write_part(Path::new(path), expect, part, parts, encoded).map(|done| {
                        if let Some(out) = done {
                            println!("{out}");
                        }
                    })
                }
                _ => Err(invalid("bad fingerprint or part numbers")),
            }
        }
        _ => Err(invalid(
            "usage: sticky-note widget new | read <path> | \
             write <path> <fingerprint|any> <part> <parts> <text>",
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
    match storage::load(path)? {
        (text, Expect::Content(fp)) => Ok(format!("{} {}", show(fp), encode(&text))),
        _ => Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("the note's file is missing: {}", path.display()),
        )),
    }
}

fn show(fp: Fingerprint) -> String {
    format!("{}:{:08x}", fp.len, fp.hash)
}

fn parse_expect(text: &str) -> Option<Expect> {
    if text == "any" {
        return Some(Expect::Anything);
    }
    let (len, hash) = text.split_once(':')?;
    Some(Expect::Content(Fingerprint {
        len: len.parse().ok()?,
        hash: u32::from_str_radix(hash, 16).ok()?,
    }))
}

/// Takes one part; after the last one, saves and returns what to print.
fn write_part(
    path: &Path,
    expect: Expect,
    part: usize,
    parts: usize,
    encoded: &str,
) -> io::Result<Option<String>> {
    check_note_path(path)?;
    if parts == 0 || part >= parts {
        return Err(invalid("part is out of range"));
    }
    let bytes = decode(encoded)?;
    if parts == 1 {
        return save(path, bytes, expect).map(Some);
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
        return Ok(None);
    }
    let all = fs::read(&staging)?;
    let result = save(path, all, expect);
    let _ = fs::remove_file(&staging);
    result.map(Some)
}

/// Replaces the note, refusing anything that isn't valid text so a garbled save can't replace
/// it, and never replacing a version written elsewhere.
fn save(path: &Path, bytes: Vec<u8>, expect: Expect) -> io::Result<String> {
    let text = String::from_utf8(bytes).map_err(|_| invalid("the text arrived garbled"))?;
    Ok(
        match storage::write_checked(path, text.as_bytes(), expect)? {
            Written::Saved(fp) => format!("saved {}", show(fp)),
            Written::ConflictCopy(copy, fp) => format!("conflict {} {}", show(fp), copy.display()),
        },
    )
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

    fn split_read(out: &str) -> (Expect, Vec<u8>) {
        let (fp, text) = out.split_once(' ').unwrap();
        (parse_expect(fp).unwrap(), decode(text).unwrap())
    }

    #[test]
    fn single_part_write_then_read() {
        let dir = temp_dir("single");
        let path = dir.join("n.md");
        fs::write(&path, "").unwrap();
        let (expect, text) = split_read(&read(&path).unwrap());
        assert!(text.is_empty());
        let out = write_part(&path, expect, 0, 1, &encode(SAMPLE))
            .unwrap()
            .unwrap();
        assert!(out.starts_with("saved "), "{out}");
        assert_eq!(fs::read_to_string(&path).unwrap(), SAMPLE);
        let (expect, text) = split_read(&read(&path).unwrap());
        assert_eq!(text, SAMPLE.as_bytes());
        // The fingerprint printed after saving is the one the next read reports.
        assert_eq!(out, format!("saved {}", show_expect(expect)));
    }

    fn show_expect(expect: Expect) -> String {
        match expect {
            Expect::Content(fp) => show(fp),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_missing_note_is_an_error_not_an_empty_note() {
        let dir = temp_dir("missing");
        assert!(read(&dir.join("gone.md")).is_err());
    }

    #[test]
    fn multi_part_write_replaces_the_note_only_at_the_end() {
        let dir = temp_dir("parts");
        let path = dir.join("n.md");
        fs::write(&path, "old").unwrap();
        let (expect, _) = split_read(&read(&path).unwrap());
        // Split mid-character: parts carry bytes and are joined before the UTF-8 check.
        let encoded = encode("héllo wörld");
        let (a, b) = encoded.split_at(encoded.find("%B6").unwrap());
        assert_eq!(write_part(&path, expect, 0, 2, a).unwrap(), None);
        assert_eq!(fs::read_to_string(&path).unwrap(), "old");
        assert!(write_part(&path, expect, 1, 2, b).unwrap().is_some());
        assert_eq!(fs::read_to_string(&path).unwrap(), "héllo wörld");
        assert!(!staging_path(&path).exists());
    }

    #[test]
    fn an_edit_made_elsewhere_is_kept_and_the_widget_text_goes_to_a_copy() {
        let dir = temp_dir("conflict");
        let path = dir.join("n.md");
        fs::write(&path, "seen by the widget").unwrap();
        let (expect, _) = split_read(&read(&path).unwrap());
        fs::write(&path, "edited in another app").unwrap();
        let out = write_part(&path, expect, 0, 1, "typed%20in%20widget")
            .unwrap()
            .unwrap();
        let rest = out.strip_prefix("conflict ").expect(&out);
        let (_, copy) = rest.split_once(' ').unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "edited in another app");
        assert_eq!(fs::read_to_string(copy).unwrap(), "typed in widget");
    }

    #[test]
    fn garbled_text_keeps_the_old_note() {
        let dir = temp_dir("garbled");
        let path = dir.join("n.md");
        fs::write(&path, "keep me").unwrap();
        assert!(write_part(&path, Expect::Anything, 0, 1, "%FF%FE").is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "keep me");
    }

    #[test]
    fn refuses_paths_that_are_not_notes() {
        let dir = temp_dir("paths");
        let other = dir.join("config.toml");
        fs::write(&other, "x").unwrap();
        assert!(write_part(&other, Expect::Anything, 0, 1, "y").is_err());
        assert!(read(&other).is_err());
        assert_eq!(fs::read_to_string(&other).unwrap(), "x");
    }

    #[test]
    fn fingerprints_parse() {
        assert_eq!(parse_expect("any"), Some(Expect::Anything));
        assert_eq!(
            parse_expect("5:0a0b0c0d"),
            Some(Expect::Content(Fingerprint {
                len: 5,
                hash: 0x0a0b0c0d
            }))
        );
        assert_eq!(parse_expect("5"), None);
        assert_eq!(parse_expect("x:1"), None);
    }
}
