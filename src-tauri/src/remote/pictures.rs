//! The pictures of the manager's conversation, for the phone. The phone never names a file: it asks
//! for a picture by the id it was given with the conversation, and gets only picture files.
use base64::Engine;
use crewroom_core::talk::Picture;
use sha2::{Digest, Sha256};
use std::path::Path;

/// Kinds the phone is sent. No SVG: it is a document that can carry script.
const KINDS: &[(&str, &str)] = &[("png", "image/png"), ("jpg", "image/jpeg"), ("jpeg", "image/jpeg"), ("gif", "image/gif"), ("webp", "image/webp"), ("bmp", "image/bmp")];
const MAX_BYTES: u64 = 8_000_000;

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
}
