use anyhow::Result;
use once_cell::sync::Lazy;
use regex::Regex;
use rusqlite::{Connection, OpenFlags};
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;
use std::time::UNIX_EPOCH;

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct AccessDenied(pub String);

/// File names that can hold credentials. They are never opened, even inside an allowed root.
static DENIED_FILES: Lazy<Vec<Regex>> = Lazy::new(|| {
    ["(?i)credential", r"(?i)^auth\.json$", r"(?i)\.key$", r"(?i)\.pem$", r"(?i)^\.env", "(?i)secret", "(?i)cookie"]
        .iter()
        .map(|p| Regex::new(p).unwrap())
        .collect()
});

/// Folder names that can hold credentials. Nothing below them is listed or opened.
static DENIED_DIRS: Lazy<Vec<Regex>> = Lazy::new(|| ["(?i)secret", "(?i)credential"].iter().map(|p| Regex::new(p).unwrap()).collect());

/// Makes a path absolute and removes `.` and `..` without touching the disk.
pub fn resolve(p: &Path) -> PathBuf {
    let abs = std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf());
    let mut out = PathBuf::new();
    for c in abs.components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn key(p: &Path) -> String {
    let s = p.to_string_lossy().replace('\\', "/");
    let s = s.trim_end_matches('/').to_string();
    if cfg!(windows) {
        s.to_lowercase()
    } else {
        s
    }
}

/// Read-only file access limited to a fixed list of folders.
/// Every reader goes through this type, so a missed check in one reader cannot open a secret.
pub struct SafeFs {
    roots: Vec<PathBuf>,
    opened: Mutex<Vec<String>>,
}

impl SafeFs {
    pub fn new<I: IntoIterator<Item = PathBuf>>(roots: I) -> Self {
        SafeFs { roots: roots.into_iter().map(|r| resolve(&r)).collect(), opened: Mutex::new(Vec::new()) }
    }

    /// Every file opened so far, without duplicates.
    pub fn opened(&self) -> Vec<String> {
        let mut seen = std::collections::HashSet::new();
        self.opened.lock().unwrap().iter().filter(|p| seen.insert((*p).clone())).cloned().collect()
    }

    fn note(&self, p: &Path) {
        self.opened.lock().unwrap().push(p.to_string_lossy().into_owned());
    }

    /// Returns the absolute path when it may be read, otherwise an `AccessDenied` error.
    pub fn check(&self, p: &Path) -> Result<PathBuf, AccessDenied> {
        let abs = resolve(p);
        let k = key(&abs);
        let root = self
            .roots
            .iter()
            .find(|r| {
                let rk = key(r);
                k == rk || k.starts_with(&format!("{rk}/"))
            })
            .ok_or_else(|| AccessDenied(format!("Outside the folders Crewroom reads: {}", abs.display())))?;
        let rel = k[key(root).len()..].trim_start_matches('/').to_string();
        let mut parts: Vec<&str> = rel.split('/').filter(|s| !s.is_empty()).collect();
        let file = parts.pop();
        if parts.iter().any(|d| DENIED_DIRS.iter().any(|re| re.is_match(d))) {
            return Err(AccessDenied(format!("Inside a folder that may hold credentials: {}", abs.display())));
        }
        if let Some(f) = file {
            if DENIED_FILES.iter().any(|re| re.is_match(f)) {
                return Err(AccessDenied(format!("File may hold credentials: {}", abs.display())));
            }
        }
        Ok(abs)
    }

    pub fn is_allowed(&self, p: &Path) -> bool {
        self.check(p).is_ok()
    }

    pub fn exists(&self, p: &Path) -> bool {
        self.check(p).map(|a| a.exists()).unwrap_or(false)
    }

    /// Lists files below a folder, sorted. Denied entries and symbolic links are skipped, never opened.
    pub fn list_files(&self, dir: &Path, recursive: bool, matcher: Option<&dyn Fn(&str) -> bool>) -> Vec<PathBuf> {
        let mut out = Vec::new();
        self.walk(dir, recursive, matcher, &mut out);
        out.sort();
        out
    }

    fn walk(&self, dir: &Path, recursive: bool, matcher: Option<&dyn Fn(&str) -> bool>, out: &mut Vec<PathBuf>) {
        let Ok(checked) = self.check(dir) else { return };
        let Ok(entries) = fs::read_dir(&checked) else { return };
        for entry in entries.flatten() {
            let full = dir.join(entry.file_name());
            let Ok(ft) = entry.file_type() else { continue };
            if ft.is_symlink() || !self.is_allowed(&full) {
                continue;
            }
            if ft.is_dir() {
                if recursive {
                    self.walk(&full, recursive, matcher, out);
                }
            } else if ft.is_file() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if matcher.map_or(true, |m| m(&name)) {
                    out.push(full);
                }
            }
        }
    }

    /// File size and change time in ms. Reads metadata only, so it is not listed in `opened`.
    pub fn stat(&self, p: &Path) -> Result<(f64, u64)> {
        let meta = fs::metadata(self.check(p)?)?;
        let ms = meta.modified()?.duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64() * 1000.0).unwrap_or(0.0);
        Ok((ms, meta.len()))
    }

    /// Opens a SQLite database read-only.
    pub fn open_db(&self, p: &Path) -> Result<Connection> {
        let abs = self.check(p)?;
        self.note(&abs);
        let conn = Connection::open_with_flags(&abs, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
        conn.busy_timeout(std::time::Duration::from_millis(1500))?;
        Ok(conn)
    }

    pub fn read_text(&self, p: &Path) -> Result<String> {
        let abs = self.check(p)?;
        self.note(&abs);
        Ok(String::from_utf8_lossy(&fs::read(&abs)?).into_owned())
    }

    /// Streams a file line by line, so very large transcripts never sit in memory at once.
    /// Invalid UTF-8 is replaced, like a text decoder would.
    pub fn lines(&self, p: &Path) -> Result<impl Iterator<Item = String>> {
        let abs = self.check(p)?;
        self.note(&abs);
        let mut reader = BufReader::with_capacity(1 << 16, fs::File::open(&abs)?);
        let mut buf = Vec::new();
        Ok(std::iter::from_fn(move || {
            buf.clear();
            match reader.read_until(b'\n', &mut buf) {
                Ok(0) | Err(_) => None,
                Ok(_) => {
                    while matches!(buf.last(), Some(b'\n' | b'\r')) {
                        buf.pop();
                    }
                    Some(String::from_utf8_lossy(&buf).into_owned())
                }
            }
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_outside_and_credentials() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("hist");
        fs::create_dir_all(root.join("secrets")).unwrap();
        fs::write(root.join("a.jsonl"), "x\n").unwrap();
        fs::write(root.join("auth.json"), "{}").unwrap();
        fs::write(root.join("secrets").join("b.jsonl"), "x").unwrap();
        let sfs = SafeFs::new([root.clone()]);
        assert!(sfs.check(&root.join("a.jsonl")).is_ok());
        assert!(sfs.check(&root.join("auth.json")).is_err());
        assert!(sfs.check(&root.join("secrets").join("b.jsonl")).is_err());
        assert!(sfs.check(&tmp.path().join("other.txt")).is_err());
        assert!(sfs.check(&root.join("..").join("other.txt")).is_err());
        let files = sfs.list_files(&root, true, None);
        assert_eq!(files.len(), 1);
    }
}
