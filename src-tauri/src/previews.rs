//! Pictures of conversations as the desk shows them. A conversation can hold hundreds of
//! screenshots; the window is only ever given a small copy of each, once, by the file it is in.
//! Pictures kept inside a history file are written out once to a folder of Crewroom's own, so the
//! conversation itself reaches the window without them every time it is read again.
use base64::Engine;
use crewroom_core::talk::{Picture, TalkTurn};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::path::Path;

/// The longest side of a picture as the desk shows it, enlarged included.
const SIDE: u32 = 1600;
/// A picture this small is sent as it is.
const SMALL: usize = 300_000;

fn data_url(kind: &str, bytes: &[u8]) -> String {
    format!("data:{kind};base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes))
}

/// A copy of the picture fit for the window: itself when small, else made smaller as a JPEG.
/// Nothing when it cannot be read as a picture.
pub fn preview(bytes: &[u8], kind: &str) -> Option<String> {
    if bytes.len() <= SMALL {
        return Some(data_url(kind, bytes));
    }
    let img = image::load_from_memory(bytes).ok()?;
    let img = if img.width().max(img.height()) > SIDE { img.thumbnail(SIDE, SIDE) } else { img };
    let mut out = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgb8(img.to_rgb8()).write_to(&mut out, image::ImageFormat::Jpeg).ok()?;
    Some(data_url("image/jpeg", out.get_ref()))
}

/// Writes a picture kept inside a history (a `data:` address) to `dir` once and gives its path.
pub fn keep_inline(dir: &Path, data: &str) -> Option<String> {
    let body = data.strip_prefix("data:")?.split_once(";base64,")?.1;
    let name: String = Sha256::digest(body.as_bytes()).iter().take(12).map(|b| format!("{b:02x}")).collect();
    // Already written: the name stands for what it holds.
    if let Some(f) = ["png", "jpg", "gif", "webp"].iter().map(|e| dir.join(format!("{name}.{e}"))).find(|f| f.is_file()) {
        return Some(f.to_string_lossy().into_owned());
    }
    let bytes = base64::engine::general_purpose::STANDARD.decode(body).ok()?;
    let ext = crate::remote::pictures::kind_of(&bytes)?;
    std::fs::create_dir_all(dir).ok()?;
    let file = dir.join(format!("{name}.{ext}"));
    std::fs::write(&file, &bytes).ok()?;
    Some(file.to_string_lossy().into_owned())
}

/// Writes the pictures kept inside these turns out to `dir`, so the turns point to files instead of
/// holding the pictures; one that is not a picture is left out.
pub fn write_out(turns: &mut [TalkTurn], dir: &Path) {
    for t in turns.iter_mut() {
        if t.pictures.iter().all(|p| p.data.is_none()) {
            continue;
        }
        t.pictures = std::mem::take(&mut t.pictures)
            .into_iter()
            .filter_map(|p| match p.data.as_deref() {
                Some(d) => keep_inline(dir, d).map(|path| Picture { path: Some(path), data: None }),
                None => Some(p),
            })
            .collect();
    }
}

/// The turns as the desk is sent them: a picture Crewroom wrote out of the history (one in `dir`)
/// is marked `inline`, so the desk shows it as part of the message rather than as a file to open.
pub fn desk_turns(turns: &[TalkTurn], dir: &Path) -> Vec<Value> {
    turns
        .iter()
        .map(|t| {
            let mut v = json!(t);
            if let Some(list) = v.get_mut("pictures").and_then(Value::as_array_mut) {
                for p in list.iter_mut() {
                    if p["path"].as_str().is_some_and(|f| Path::new(f).starts_with(dir)) {
                        p["inline"] = json!(true);
                    }
                }
            }
            v
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(w: u32, h: u32) -> Vec<u8> {
        // Noise, so the file is large the way a screenshot is.
        let img = image::RgbImage::from_fn(w, h, |x, y| image::Rgb([(x * 7 + y * 13) as u8, (x ^ y) as u8, (x * y) as u8]));
        let mut out = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgb8(img).write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }

    fn decoded(url: &str) -> image::DynamicImage {
        let body = url.split_once(";base64,").unwrap().1;
        image::load_from_memory(&base64::engine::general_purpose::STANDARD.decode(body).unwrap()).unwrap()
    }

    #[test]
    fn a_large_picture_reaches_the_window_small() {
        let big = png(3840, 2160);
        assert!(big.len() > SMALL);
        let p = preview(&big, "image/png").unwrap();
        assert!(p.starts_with("data:image/jpeg;base64,"));
        assert!(p.len() < big.len(), "{} vs {}", p.len(), big.len());
        let img = decoded(&p);
        assert_eq!((img.width(), img.height()), (1600, 900), "the shape is kept");
        let small = png(40, 30);
        assert_eq!(preview(&small, "image/png").unwrap(), data_url("image/png", &small), "a small one as it is");
        assert_eq!(preview(&vec![7u8; SMALL + 1], "image/png"), None, "not a picture");
    }

    #[test]
    fn a_picture_inside_a_history_is_sent_once_as_a_file() {
        let dir = tempfile::tempdir().unwrap();
        let bytes = png(20, 20);
        let data = data_url("image/png", &bytes);
        let turn = TalkTurn { role: "assistant".into(), text: "bak".into(), steps: vec![], pictures: vec![Picture { path: None, data: Some(data.clone()) }, Picture { path: Some(r"C:\shots\a.png".into()), data: None }, Picture { path: None, data: Some("data:image/png;base64,bm90IGEgcGljdHVyZQ==".into()) }] };
        let mut turns = vec![turn.clone()];
        write_out(&mut turns, dir.path());
        let sent = desk_turns(&turns, dir.path());
        let text = serde_json::to_string(&sent).unwrap();
        assert!(!text.contains("base64"), "{text}");
        let pics = sent[0]["pictures"].as_array().unwrap();
        assert_eq!(pics.len(), 2, "what is not a picture is left out");
        assert_eq!(pics[0]["inline"], true);
        let file = pics[0]["path"].as_str().unwrap().to_string();
        assert_eq!(std::fs::read(&file).unwrap(), bytes);
        assert_eq!(pics[1]["path"], r"C:\shots\a.png");
        let mut again = vec![turn];
        write_out(&mut again, dir.path());
        let again = desk_turns(&again, dir.path());
        assert_eq!(again[0]["pictures"][0]["path"].as_str(), Some(file.as_str()), "the same file the next time");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}
