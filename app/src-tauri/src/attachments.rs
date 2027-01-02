//! Opens and saves attachments, and shows the original of a message. The page names a message and a position in it, never a path.

use crate::storage::Storage;
use heron_core::Stored;
use heron_store::{MailError, Store};
use serde::Serialize;
use std::{
    fs, io,
    path::{Path, PathBuf},
    time::{Duration, UNIX_EPOCH},
};
use tauri::{State, WebviewWindow};

/// A longer name is cut in the middle, so that its start and its real ending stay.
const LONGEST_NAME: usize = 120;
const NAME_END: usize = 40;
/// How much of the original of a message shows.
const LONGEST_SOURCE: usize = 500_000;
/// What stands where an attachment was that is no longer kept.
const GAP: &[u8] = b"[Heron no longer keeps the data of this attachment on this computer.]\r\n";

/// The folder of the temporary copies that other programs open.
pub struct Temp(pub PathBuf);

/// What became of opening or saving an attachment.
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "is", rename_all = "camelCase")]
pub enum Answer {
    Opened,
    Saved,
    Canceled,
    /// It is not on this computer any more.
    Gone,
    /// And Heron cannot get it from the server yet.
    NoDownload,
    /// The person has to say yes first.
    Ask {
        name: String,
        kind: &'static str,
    },
    /// Heron only saves it.
    Blocked {
        name: String,
        kind: &'static str,
    },
}

#[derive(Debug, Serialize)]
pub struct Source {
    text: String,
    /// It is only the first part.
    cut: bool,
    /// Attachments are not there, so it is not the whole original.
    missing: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Risk {
    /// Opens at once.
    Open,
    /// Opens after a question.
    Ask(&'static str),
    /// Never opens from Heron, because opening it runs it.
    Never(&'static str),
}

/// Goes by the ending, as Windows does. Only the endings that are known to be harmless open without a question.
fn risk(name: &str) -> Risk {
    let ending = name
        .rsplit_once('.')
        .map_or_else(String::new, |(_, ending)| ending.to_ascii_lowercase());
    match ending.as_str() {
        "pdf" | "txt" | "log" | "md" | "csv" | "tsv" | "json" | "ics" | "vcf" | "eml" | "png" | "jpg" | "jpeg"
        | "gif" | "bmp" | "tif" | "tiff" | "webp" | "heic" | "avif" | "mp3" | "wav" | "m4a" | "flac" | "ogg"
        | "opus" | "mp4" | "mov" | "avi" | "mkv" | "webm" | "docx" | "dotx" | "xlsx" | "xltx" | "pptx" | "potx"
        | "ppsx" | "odt" | "ods" | "odp" | "zip" | "epub" => Risk::Open,
        "exe" | "com" | "scr" | "pif" | "cpl" | "dll" | "jar" | "jnlp" | "msc" | "gadget" | "application"
        | "appref-ms" | "mde" | "accde" | "accdr" | "app" | "xbap" => Risk::Never("a program"),
        "accda" | "mda" | "ade" | "adp" | "mdb" | "mdt" | "mdw" | "mdz" => Risk::Never("a database that can run code"),
        "bat" | "cmd" | "ps1" | "psm1" | "psd1" | "vbs" | "vbe" | "js" | "jse" | "wsf" | "wsh" | "ws" | "hta"
        | "py" | "pyw" | "pyc" | "pyo" | "pyz" | "pyzw" | "rb" | "pl" | "sh" | "csh" | "ksh" | "chm" | "hlp"
        | "its" | "sct" | "wsc" | "ps1xml" | "ps2" | "ps2xml" | "psc1" | "psc2" | "psdm1" | "cdxml" | "msh"
        | "msh1" | "msh2" | "mshxml" | "msh1xml" | "msh2xml" | "bgi" | "fxp" | "prg" | "pcd" | "vsmacros" | "ahk"
        | "au3" => Risk::Never("a script"),
        "lnk" | "url" | "website" | "scf" | "library-ms" | "search-ms" | "settingcontent-ms" | "appcontent-ms"
        | "shb" | "shs" | "grp" | "xnk" | "mad" | "maf" | "mag" | "mam" | "maq" | "mar" | "mas" | "mat" | "mau"
        | "mav" | "maw" => Risk::Never("a shortcut"),
        "msi" | "msp" | "mst" | "msix" | "msixbundle" | "appx" | "appxbundle" | "appinstaller" | "diagcab" | "msu"
        | "vsto" | "xll" | "wll" | "xla" | "xlam" | "ppa" | "ppam" | "diagpkg" | "diagcfg" | "osd" | "webpnp"
        | "printerexport" => Risk::Never("an installer or add-in"),
        "reg" | "inf" | "ins" | "isp" | "prf" | "ops" | "ppkg" | "theme" | "themepack" | "deskthemepack" => {
            Risk::Never("a file that changes Windows settings")
        }
        "iso" | "img" | "vhd" | "vhdx" => Risk::Ask("a disk image"),
        "htm" | "html" | "xht" | "xhtml" | "mht" | "mhtml" | "shtml" | "svg" | "svgz" => {
            Risk::Ask("a web page or drawing that can run scripts")
        }
        "doc" | "dot" | "xls" | "xlt" | "ppt" | "pps" | "docm" | "dotm" | "xlsm" | "xlsb" | "xltm" | "pptm"
        | "potm" | "ppsm" | "sldm" => Risk::Ask("an Office file that can run macros"),
        "7z" | "rar" | "tar" | "gz" | "tgz" | "bz2" | "xz" | "cab" | "ace" | "arj" | "lzh" => {
            Risk::Ask("an archive of an unusual kind")
        }
        _ => Risk::Ask("a kind of file that Heron does not know"),
    }
}

/// Characters that show nothing, or that change the direction of the text around them.
fn unseen(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}' | '\u{180b}'..='\u{180f}'
            | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{2800}' | '\u{3164}' | '\u{fe00}'..='\u{fe0f}'
            | '\u{feff}' | '\u{ffa0}' | '\u{fff0}'..='\u{fffb}' | '\u{e0000}'..='\u{e0fff}')
}

/// A file name from a stranger, made safe for Windows. What it shows is what it is.
fn safe_name(name: &str) -> String {
    let plain: String = name
        .chars()
        .filter(|&c| !unseen(c))
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            c if c.is_whitespace() => ' ',
            c => c,
        })
        .collect();
    // Many spaces would push the real ending out of sight.
    let words: Vec<&str> = plain.split(' ').filter(|word| !word.is_empty()).collect();
    // Windows drops dots and spaces at the end, and a dot at the start hides a file on other systems.
    let mut name = words.join(" ").trim_matches(['.', ' ']).to_string();
    let length = name.chars().count();
    if length > LONGEST_NAME {
        let start: String = name.chars().take(LONGEST_NAME - NAME_END - 1).collect();
        let end: String = name.chars().skip(length - NAME_END).collect();
        name = format!("{start}~{end}");
    }
    if name.is_empty() {
        return "attachment".into();
    }
    if reserved(&name) {
        name.insert(0, '_');
    }
    name
}

/// Names that Windows takes for a device, whatever their ending.
fn reserved(name: &str) -> bool {
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    let numbered = ["COM", "LPT"].iter().any(|device| {
        stem.strip_prefix(device).is_some_and(|rest| {
            let mut rest = rest.chars();
            matches!(
                (rest.next(), rest.next()),
                (Some('0'..='9' | '\u{b9}' | '\u{b2}' | '\u{b3}'), None)
            )
        })
    });
    numbered || ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"].contains(&stem.as_str())
}

/// Windows' mark of the web, so that SmartScreen and Office treat the file as one from the internet.
fn mark(path: &Path) -> io::Result<()> {
    // Only Windows keeps such a second stream of a file.
    if cfg!(windows) {
        let mut stream = path.as_os_str().to_owned();
        stream.push(":Zone.Identifier");
        fs::write(stream, "[ZoneTransfer]\r\nZoneId=3\r\n")?;
    }
    Ok(())
}

/// Writes a temporary copy in a folder of its own, so that two with the same name do not meet, also while one is open.
fn copy(temp: &Path, name: &str, bytes: &[u8]) -> io::Result<PathBuf> {
    fs::create_dir_all(temp)?;
    let mut number = 1;
    let own = loop {
        let own = temp.join(number.to_string());
        match fs::create_dir(&own) {
            Ok(()) => break own,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => number += 1,
            Err(error) => return Err(error),
        }
    };
    let path = own.join(name);
    fs::write(&path, bytes)?;
    // Read-only, so that an editor asks where to save, because the copy goes away. The mark and the note come first,
    // because a read-only file takes none.
    let kept = mark(&path).and_then(|()| keep_note(&path));
    if let Err(error) = kept.and_then(|()| set_read_only(&path, true)) {
        // Without all three, it must not open.
        let _ = fs::remove_file(&path);
        return Err(error);
    }
    Ok(path)
}

/// A second stream of a copy, where Heron notes what it wrote.
fn note_stream(path: &Path) -> PathBuf {
    let mut stream = path.as_os_str().to_owned();
    stream.push(":Heron");
    stream.into()
}

/// The length, the time of the last change, and the name of a file, as they are now.
fn note(path: &Path) -> Option<String> {
    let file = fs::symlink_metadata(path).ok()?;
    let changed = file.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    let name = path.file_name()?.to_str()?;
    Some(format!("{} {} {name}", file.len(), changed.as_nanos()))
}

fn keep_note(path: &Path) -> io::Result<()> {
    // A second back, because the clock of Windows moves in steps, and a change right after this must have another time.
    let changed = fs::metadata(path)?.modified()? - Duration::from_secs(1);
    let set = || fs::File::options().write(true).open(path)?.set_modified(changed);
    set()?;
    let note = note(path).ok_or(io::ErrorKind::InvalidData)?;
    fs::write(note_stream(path), note)?;
    // Writing a stream counts as a change of the file.
    set()
}

/// Whether Heron wrote this file and it is still as it was: a plain read-only file whose note fits it. A file that
/// another program saved has no note, a changed one has another time, and a copy under another name does not fit.
fn unchanged_copy(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|file| file.is_file() && file.permissions().readonly())
        && fs::read_to_string(note_stream(path))
            .ok()
            .is_some_and(|kept| Some(kept) == note(path))
}

/// Deletes the temporary copies, at the start and before Heron ends. Everything else stays, and its folder with it,
/// because a person can save their work there. A copy that another program holds stays until the next time.
pub fn clean(temp: &Path) {
    // Never through a junction or a link, because what is behind it is not Heron's.
    if !fs::symlink_metadata(temp).is_ok_and(|temp| temp.is_dir()) {
        return;
    }
    for folder in fs::read_dir(temp).into_iter().flatten().flatten() {
        // The folders that `copy` makes have numbers for names.
        let numbered = folder
            .file_name()
            .to_str()
            .is_some_and(|name| name.parse::<u32>().is_ok());
        if !numbered || !folder.file_type().is_ok_and(|kind| kind.is_dir()) {
            continue;
        }
        let folder = folder.path();
        for file in fs::read_dir(&folder).into_iter().flatten().flatten() {
            let path = file.path();
            // Windows does not delete a read-only file.
            if unchanged_copy(&path) && set_read_only(&path, false).is_ok() && fs::remove_file(&path).is_err() {
                // One that stays is read-only again.
                let _ = set_read_only(&path, true);
            }
        }
        // Only an empty folder goes.
        let _ = fs::remove_dir(&folder);
    }
}

// Heron runs on Windows, where this changes only the read-only attribute.
#[allow(clippy::permissions_set_readonly_false)]
fn set_read_only(path: &Path, read_only: bool) -> io::Result<()> {
    let mut permissions = fs::metadata(path)?.permissions();
    permissions.set_readonly(read_only);
    fs::set_permissions(path, permissions)
}

/// An attachment with its safe name, and its bytes if they are still here.
struct Found {
    name: String,
    bytes: Option<Vec<u8>>,
}

fn find(store: &Store, uid: &str, position: usize) -> Result<Found, MailError> {
    let id = store.message_id(uid)?;
    let message = store.message(id)?;
    let attachment = message.parts.get(position).and_then(|part| part.attachment.as_ref());
    let name = safe_name(&attachment.ok_or(MailError::Unknown)?.name);
    let bytes = match store.attachment(id, position) {
        Ok(bytes) => Some(bytes),
        Err(MailError::NotKept) => None,
        Err(error) => return Err(error),
    };
    Ok(Found { name, bytes })
}

/// Gets the attachments of a message from its server again. Sync will do this.
// shortcut: not possible until sync can fetch one message.
fn download(_uid: &str) -> bool {
    false
}

/// Opens a temporary copy with the program that `start` gives it to, unless its kind does not allow that.
fn open_found(
    found: Found,
    temp: &Path,
    sure: bool,
    start: impl FnOnce(&Path) -> io::Result<()>,
) -> io::Result<Answer> {
    let Some(bytes) = found.bytes else {
        return Ok(Answer::Gone);
    };
    let name = found.name;
    match risk(&name) {
        Risk::Never(kind) => return Ok(Answer::Blocked { name, kind }),
        Risk::Ask(kind) if !sure => return Ok(Answer::Ask { name, kind }),
        _ => {}
    }
    start(&copy(temp, &name, &bytes)?)?;
    Ok(Answer::Opened)
}

#[tauri::command(async)]
pub fn open_attachment(
    storage: State<Storage>,
    temp: State<Temp>,
    uid: String,
    position: usize,
    sure: bool,
    download: bool,
) -> Result<Answer, ()> {
    let look = || storage.with(|store, _| find(store, &uid, position));
    let mut found = look()?;
    if found.bytes.is_none() && download {
        if !self::download(&uid) {
            return Ok(Answer::NoDownload);
        }
        found = look()?;
    }
    open_found(found, &temp.0, sure, |path| open::that_detached(path)).map_err(drop)
}

#[tauri::command]
pub async fn save_attachment(
    window: WebviewWindow,
    storage: State<'_, Storage>,
    uid: String,
    position: usize,
) -> Result<Answer, ()> {
    let found = storage.with(|store, _| find(store, &uid, position))?;
    let Some(bytes) = found.bytes else {
        return Ok(Answer::Gone);
    };
    // The person chooses the place in Windows' own dialog, which also asks before it replaces a file.
    let chosen = rfd::AsyncFileDialog::new()
        .set_parent(&window)
        .set_title("Save as")
        .set_file_name(found.name)
        .save_file();
    let Some(file) = chosen.await else {
        return Ok(Answer::Canceled);
    };
    fs::write(file.path(), bytes).map_err(drop)?;
    // shortcut: a drive that cannot hold the mark, such as a FAT32 stick, gets the file without it.
    let _ = mark(file.path());
    Ok(Answer::Saved)
}

/// The original without the attachments that are not here: the headers and the text parts.
fn without_attachments(message: &Stored) -> Vec<u8> {
    let mut raw = message.headers.clone();
    for part in &message.parts {
        raw.extend_from_slice(&part.headers);
        raw.extend_from_slice(part.body.as_deref().unwrap_or(GAP));
        raw.extend_from_slice(&part.after);
    }
    raw
}

/// As text, and only the first part of a very large one.
fn shown(raw: &[u8], missing: bool) -> Source {
    Source {
        text: String::from_utf8_lossy(&raw[..raw.len().min(LONGEST_SOURCE)]).into_owned(),
        cut: raw.len() > LONGEST_SOURCE,
        missing,
    }
}

fn source(store: &Store, uid: &str) -> Result<Source, MailError> {
    let id = store.message_id(uid)?;
    match store.original(id) {
        Ok(raw) => Ok(shown(&raw, false)),
        Err(MailError::NotKept | MailError::Damaged | MailError::File(_)) => {
            Ok(shown(&without_attachments(&store.message(id)?), true))
        }
        Err(error) => Err(error),
    }
}

#[tauri::command(async)]
pub fn message_source(storage: State<Storage>, uid: String) -> Result<Source, ()> {
    storage.with(|store, _| source(store, &uid))
}

#[cfg(test)]
mod tests {
    use super::*;
    use heron_core::parse;

    #[test]
    fn a_name_from_a_stranger_stays_in_its_folder_and_shows_what_it_is() {
        for (given, safe) in [
            ("plan.pdf", "plan.pdf"),
            ("..\\..\\Start Menu/run.exe", "_.._Start Menu_run.exe"),
            ("C:\\x.txt", "C__x.txt"),
            ("plan.txt:stream", "plan.txt_stream"),
            ("a<b>c\"d|e?f*g", "a_b_c_d_e_f_g"),
            ("invoice\u{202e}fdp.exe", "invoicefdp.exe"),
            ("a\u{0}b\r\nc\u{200b}.txt", "abc.txt"),
            ("photo.jpg \u{a0}      .scr", "photo.jpg .scr"),
            ("run.exe. . ", "run.exe"),
            ("  .hidden", "hidden"),
            ("CON", "_CON"),
            ("con.txt", "_con.txt"),
            ("LPT9 .log", "_LPT9 .log"),
            ("com\u{b9}", "_com\u{b9}"),
            ("COM10.txt", "COM10.txt"),
            ("console.log", "console.log"),
            ("", "attachment"),
            (" ... ", "attachment"),
            ("report.pdf.exe", "report.pdf.exe"),
        ] {
            assert_eq!(safe_name(given), safe, "{given:?}");
        }
        let long = safe_name(&format!("{}.pdf.exe", "\u{e9}".repeat(300)));
        assert_eq!(long.chars().count(), LONGEST_NAME);
        assert!(long.starts_with('\u{e9}') && long.ends_with(".pdf.exe"), "{long}");
        assert_eq!(risk(&long), Risk::Never("a program"));
    }

    #[test]
    fn only_harmless_kinds_open_without_a_question() {
        for name in ["a.pdf", "A.PDF", "photo.jpeg", "sheet.xlsx", "all.zip"] {
            assert_eq!(risk(name), Risk::Open, "{name}");
        }
        for name in [
            "a.exe",
            "a.pdf.EXE",
            "a.ps1",
            "a.js",
            "a.lnk",
            "a.msi",
            "a.reg",
            "a.pyz",
            "a.pyzw",
            "a.pyc",
            "a.jnlp",
            "a.vsto",
            "a.msu",
            "a.ppa",
            "a.mde",
            "a.accde",
            "a.accdr",
            "a.accda",
            "a.mda",
            "a.ade",
            "a.adp",
            "a.sct",
            "a.wsc",
            "a.mdb",
            "a.maw",
            "a.appcontent-ms",
            "a.psc1",
            "a.hlp",
            "a.diagpkg",
            "a.theme",
        ] {
            assert!(matches!(risk(name), Risk::Never(_)), "{name}");
        }
        for name in [
            "a.iso",
            "a.html",
            "a.svg",
            "a.docm",
            "a.xls",
            "a.7z",
            "a.one",
            "a",
            "pdf",
            "a.\u{435}xe",
        ] {
            assert!(matches!(risk(name), Risk::Ask(_)), "{name}");
        }
    }

    fn found(name: &str, bytes: Option<&[u8]>) -> Found {
        Found {
            name: name.into(),
            bytes: bytes.map(<[u8]>::to_vec),
        }
    }

    #[test]
    fn a_risky_file_opens_only_after_a_yes_and_a_program_never() {
        let dir = tempfile::tempdir().unwrap();
        let temp = dir.path().join("opened");
        let mut started = vec![];
        let mut open = |name: &str, bytes: Option<&[u8]>, sure| {
            open_found(found(name, bytes), &temp, sure, |path| {
                started.push(path.to_path_buf());
                Ok(())
            })
            .unwrap()
        };
        assert_eq!(
            open("run.exe", Some(b"x"), true),
            Answer::Blocked {
                name: "run.exe".into(),
                kind: "a program"
            }
        );
        assert_eq!(
            open("page.html", Some(b"x"), false),
            Answer::Ask {
                name: "page.html".into(),
                kind: "a web page or drawing that can run scripts"
            }
        );
        assert_eq!(open("plan.pdf", None, true), Answer::Gone);
        assert!(!temp.exists(), "nothing was written for a file that did not open");
        assert_eq!(open("page.html", Some(b"one"), true), Answer::Opened);
        assert_eq!(open("page.html", Some(b"two"), true), Answer::Opened);
        assert_eq!(started, [temp.join("1/page.html"), temp.join("2/page.html")]);
        assert_eq!(fs::read(&started[0]).unwrap(), b"one");
        assert_eq!(fs::read(&started[1]).unwrap(), b"two");
    }

    #[cfg(windows)]
    #[test]
    fn a_copy_says_that_it_came_from_the_internet() {
        let dir = tempfile::tempdir().unwrap();
        let path = copy(dir.path(), "plan.pdf", b"PDF").unwrap();
        let mut stream = path.into_os_string();
        stream.push(":Zone.Identifier");
        assert_eq!(fs::read_to_string(stream).unwrap(), "[ZoneTransfer]\r\nZoneId=3\r\n");
    }

    #[test]
    fn a_copy_cannot_be_written() {
        let dir = tempfile::tempdir().unwrap();
        let first = copy(dir.path(), "plan.txt", b"one").unwrap();
        let second = copy(dir.path(), "plan.txt", b"two").unwrap();
        for path in [&first, &second] {
            assert!(fs::metadata(path).unwrap().permissions().readonly(), "{path:?}");
        }
        assert!(fs::write(&first, "changed").is_err() || cfg!(unix));
        clean(dir.path());
        assert!(!first.exists() && !second.exists());
    }

    #[cfg(windows)]
    #[test]
    fn cleaning_keeps_what_a_person_saved_or_changed() {
        let dir = tempfile::tempdir().unwrap();
        let (temp, outside) = (dir.path().join("opened"), dir.path().join("outside"));
        let first = copy(&temp, "plan.txt", b"one").unwrap();
        let folder = first.parent().unwrap();
        // Saved beside the copy, also as read-only.
        let saved = folder.join("mine.txt");
        fs::write(&saved, "work").unwrap();
        set_read_only(&saved, true).unwrap();
        // Windows takes the note and the read-only mark along.
        let duplicate = folder.join("plan - Copy.txt");
        fs::copy(&first, &duplicate).unwrap();
        // As long as before, and changed at once. More than one, because the clock can move just then.
        let changed = [(); 20].map(|()| {
            let changed = copy(&temp, "plan.txt", b"one").unwrap();
            set_read_only(&changed, false).unwrap();
            fs::write(&changed, "two").unwrap();
            set_read_only(&changed, true).unwrap();
            changed
        });
        // A junction to a folder with a copy in it. Making one needs no rights of an administrator.
        let behind = copy(&outside, "plan.txt", b"one").unwrap();
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(temp.join("99"))
            .arg(behind.parent().unwrap())
            .output()
            .unwrap();
        assert!(made.status.success());
        clean(&temp);
        assert!(!first.exists(), "an unchanged copy goes");
        for path in [&saved, &duplicate, &behind, &temp.join("99")]
            .into_iter()
            .chain(&changed)
        {
            assert!(path.exists(), "{path:?}");
        }
        // Nor when the folder of the copies is itself a junction.
        let linked = dir.path().join("linked");
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&linked)
            .arg(&outside)
            .output()
            .unwrap();
        assert!(made.status.success());
        clean(&linked);
        assert!(behind.exists());
    }

    #[test]
    fn cleaning_deletes_every_copy_and_keeps_the_folder() {
        let dir = tempfile::tempdir().unwrap();
        // No folder yet is fine too.
        clean(&dir.path().join("opened"));
        copy(dir.path(), "a.txt", b"a").unwrap();
        copy(dir.path(), "a.txt", b"b").unwrap();
        clean(dir.path());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn the_source_without_attachments_keeps_the_headers_and_the_text() {
        let raw = b"Subject: Plan\r\nContent-Type: multipart/mixed; boundary=b\r\n\r\n--b\r\nContent-Type: text/plain\r\n\r\nHello\r\n--b\r\nContent-Type: application/pdf\r\nContent-Disposition: attachment; filename=plan.pdf\r\n\r\nSECRETBYTES\r\n--b--\r\n";
        let mut message = parse(raw).stored;
        assert_eq!(without_attachments(&message), raw);
        for part in message.parts.iter_mut().filter(|part| part.attachment.is_some()) {
            part.body = None;
        }
        let source = shown(&without_attachments(&message), true);
        assert!(source.text.starts_with("Subject: Plan\r\n"), "{}", source.text);
        assert!(source.text.contains("Hello") && source.text.contains("filename=plan.pdf"));
        assert!(!source.text.contains("SECRETBYTES") && source.text.contains("no longer keeps"));
        assert!(source.missing && !source.cut);
    }

    #[test]
    fn a_very_large_source_shows_its_first_part() {
        let source = shown(&vec![b'a'; LONGEST_SOURCE + 1], false);
        assert!(source.cut);
        assert_eq!(source.text.len(), LONGEST_SOURCE);
        assert!(!shown(b"a", false).cut);
    }
}
