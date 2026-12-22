//! Pictures between the phone and the conversations. The phone never names a file: it asks for a
//! picture by the id it was given with the conversation, and gets only picture files. What it sends
//! is kept only when it is a picture, in a folder of Crewroom's own, under a name made from its bytes.
use base64::Engine;
use crewroom_core::talk::Picture;
use sha2::{Digest, Sha256};
use std::path::Path;

/// Kinds the phone is sent. No SVG: it is a document that can carry script.
const KINDS: &[(&str, &str)] = &[("png", "image/png"), ("jpg", "image/jpeg"), ("jpeg", "image/jpeg"), ("gif", "image/gif"), ("webp", "image/webp"), ("bmp", "image/bmp")];
pub const MAX_BYTES: u64 = 8_000_000;
/// How long pictures from the phone are kept: the conversations they went into read them soon after.
const KEEP_DAYS: u64 = 14;

pub fn id_of(p: &Picture) -> String {
    let what = p.path.as_deref().or(p.data.as_deref()).unwrap_or("");
    Sha256::digest(what.as_bytes()).iter().take(10).map(|b| format!("{b:02x}")).collect()
}

/// What to call it: the file's name, or nothing for one kept inside the history.
pub fn name_of(p: &Picture) -> String {
    p.path.as_deref().and_then(|p| p.rsplit(['/', '\\']).next()).unwrap_or("").to_string()
}

/// The picture's kind and bytes; nothing when it is gone, too large or not a picture.
pub fn load(p: &Picture) -> Option<(&'static str, Vec<u8>)> {
    if let Some(data) = &p.data {
        let (kind, body) = data.strip_prefix("data:")?.split_once(";base64,")?;
        let kind = KINDS.iter().find(|(_, k)| *k == kind)?.1;
        let bytes = base64::engine::general_purpose::STANDARD.decode(body).ok()?;
        return (bytes.len() as u64 <= MAX_BYTES).then_some((kind, bytes));
    }
    let path = Path::new(p.path.as_deref()?);
    let ext = path.extension()?.to_string_lossy().to_lowercase();
    let kind = KINDS.iter().find(|(e, _)| *e == ext)?.1;
    let meta = std::fs::metadata(path).ok()?;
    if !path.is_absolute() || !meta.is_file() || meta.len() > MAX_BYTES {
        return None;
    }
    Some((kind, std::fs::read(path).ok()?))
}

/// What kind of picture these bytes are, by how the file begins (not by what the sender says).
pub fn kind_of(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("png")
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("jpg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("gif")
    } else if bytes.len() > 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("webp")
    } else {
        None
    }
}

/// Keeps a picture sent from the phone in `dir` and gives its full path.
pub fn keep(dir: &Path, bytes: &[u8]) -> Result<std::path::PathBuf, String> {
    if bytes.len() as u64 > MAX_BYTES {
        return Err("too-large".into());
    }
    let ext = kind_of(bytes).ok_or("not-a-picture")?;
    let name: String = Sha256::digest(bytes).iter().take(12).map(|b| format!("{b:02x}")).collect();
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let file = dir.join(format!("{name}.{ext}"));
    std::fs::write(&file, bytes).map_err(|e| e.to_string())?;
    Ok(file)
}

/// Removes pictures from the phone older than two weeks.
pub fn sweep(dir: &Path) {
    let Ok(list) = std::fs::read_dir(dir) else { return };
    let limit = std::time::Duration::from_secs(KEEP_DAYS * 86_400);
    for e in list.flatten() {
        let old = e.metadata().ok().and_then(|m| m.modified().ok()).and_then(|t| t.elapsed().ok()).map_or(false, |a| a > limit);
        if old && e.path().is_file() {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(path: &Path) -> Picture {
        Picture { path: Some(path.to_string_lossy().into_owned()), data: None }
    }
    fn inside(data: &str) -> Picture {
        Picture { path: None, data: Some(data.into()) }
    }

    #[test]
    fn a_picture_on_the_computer_or_inside_the_history_is_read() {
        let dir = tempfile::tempdir().unwrap();
        let shot = dir.path().join("Ekran Görüntüsü.PNG");
        std::fs::write(&shot, b"png bytes").unwrap();
        assert_eq!(load(&file(&shot)), Some(("image/png", b"png bytes".to_vec())));
        assert_eq!(name_of(&file(&shot)), "Ekran Görüntüsü.PNG");
        assert_eq!(load(&inside("data:image/jpeg;base64,aGVsbG8=")), Some(("image/jpeg", b"hello".to_vec())));
        assert_ne!(id_of(&file(&shot)), id_of(&inside("data:image/jpeg;base64,aGVsbG8=")));
    }

    #[test]
    fn nothing_but_pictures_of_a_sensible_size_is_read() {
        let dir = tempfile::tempdir().unwrap();
        let secret = dir.path().join("keys.txt");
        std::fs::write(&secret, b"secret").unwrap();
        assert_eq!(load(&file(&secret)), None);
        assert_eq!(load(&file(&dir.path().join("gone.png"))), None);
        assert_eq!(load(&file(Path::new("relative.png"))), None);
        let big = dir.path().join("big.png");
        std::fs::File::create(&big).unwrap().set_len(MAX_BYTES + 1).unwrap();
        assert_eq!(load(&file(&big)), None);
        assert_eq!(load(&inside("data:image/svg+xml;base64,PHN2Zy8+")), None);
        assert_eq!(load(&inside("data:text/html;base64,aGVsbG8=")), None);
        assert_eq!(load(&inside("data:image/png;base64,not base64!")), None);
    }

    #[test]
    fn only_real_pictures_from_the_phone_are_kept() {
        let dir = tempfile::tempdir().unwrap();
        let png = b"\x89PNG\r\n\x1a\nrest of it";
        let kept = keep(dir.path(), png).unwrap();
        assert!(kept.is_absolute() || dir.path().is_relative());
        assert_eq!(kept.extension().unwrap(), "png");
        assert_eq!(std::fs::read(&kept).unwrap(), png);
        assert_eq!(keep(dir.path(), png).unwrap(), kept, "the same picture twice is one file");
        assert_eq!(load(&file(&kept)), Some(("image/png", png.to_vec())), "the phone can see it again in the conversation");
        assert_eq!(kind_of(&[0xFF, 0xD8, 0xFF, 0xE0]), Some("jpg"));
        assert_eq!(kind_of(b"GIF89a.."), Some("gif"));
        assert_eq!(kind_of(b"RIFF\0\0\0\0WEBPVP8 "), Some("webp"));
        assert_eq!(keep(dir.path(), b"<svg onload=alert(1)>").unwrap_err(), "not-a-picture");
        assert_eq!(keep(dir.path(), b"MZ\x90\0 an exe").unwrap_err(), "not-a-picture");
        assert_eq!(keep(dir.path(), &vec![0xFF; MAX_BYTES as usize + 1]).unwrap_err(), "too-large");
        sweep(dir.path());
        assert!(kept.is_file(), "a new picture stays");
    }
}
