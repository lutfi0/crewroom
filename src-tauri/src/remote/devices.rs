//! Which phones may use this Crewroom, and the one-time code that lets a new one in (no Tauri types,
//! so it is unit tested). A phone holds a random key; only the key's hash is kept here.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

/// How long a pairing code works.
pub const CODE_MS: i64 = 10 * 60_000;
/// How long a right PIN keeps a phone unlocked.
pub const UNLOCKED_MS: i64 = 10 * 60_000;
/// Wrong PINs after which the phone has to be paired again.
const PIN_TRIES: u8 = 5;
/// Wrong codes after which the code is withdrawn.
const CODE_TRIES: u8 = 5;
/// Letters and digits that are not mistaken for one another when typed from a screen.
const ALPHABET: &[u8] = b"ABCDEFGHJKMNPQRSTUVWXYZ23456789";

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Config {
    pub enabled: bool,
    /// Ask the computer not to sleep while phone access is on.
    pub keep_awake: bool,
    /// ...but only while it is plugged in.
    pub only_on_power: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Device {
    pub id: String,
    pub name: String,
    pub hash: String,
    pub added: i64,
    pub seen: i64,
}

pub fn load_config(dir: &Path) -> Config {
    std::fs::read_to_string(dir.join("config.json"))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or(Config { enabled: false, keep_awake: true, only_on_power: false })
}

pub fn save_config(dir: &Path, c: &Config) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    std::fs::write(dir.join("config.json"), serde_json::to_string_pretty(c).unwrap_or_default())
}

/// A random key, as 64 hex characters.
pub fn new_key() -> String {
    let mut b = [0u8; 32];
    getrandom::fill(&mut b).expect("the system has no random numbers");
    hex(&b)
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn hash(key: &str) -> String {
    hex(&Sha256::digest(key.as_bytes()))
}

#[derive(Serialize, Deserialize)]
struct Pin {
    salt: String,
    hash: String,
}

#[derive(Debug, PartialEq)]
pub enum Unlock {
    Ok,
    NoPin,
    Wrong,
    /// Too many wrong ones: the phone is no longer paired.
    Removed,
}

struct Code {
    text: String,
    until: i64,
    tries: u8,
}

pub struct Devices {
    file: PathBuf,
    list: Vec<Device>,
    code: Option<Code>,
    /// Until when each phone is unlocked, and how often it got the PIN wrong.
    open: std::collections::HashMap<String, (i64, u8)>,
}

impl Devices {
    pub fn load(dir: &Path) -> Devices {
        let file = dir.join("devices.json");
        let list = std::fs::read_to_string(&file).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        Devices { file, list, code: None, open: Default::default() }
    }

    fn save(&self) -> std::io::Result<()> {
        if let Some(dir) = self.file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(&self.file, serde_json::to_string_pretty(&self.list).unwrap_or_default())
    }

    pub fn list(&self) -> &[Device] {
        &self.list
    }

    /// A fresh pairing code; the one before it stops working.
    pub fn new_code(&mut self, now: i64) -> String {
        let mut b = [0u8; 8];
        getrandom::fill(&mut b).expect("the system has no random numbers");
        let text: String = b.iter().map(|x| ALPHABET[*x as usize % ALPHABET.len()] as char).collect();
        self.code = Some(Code { text: text.clone(), until: now + CODE_MS, tries: 0 });
        text
    }

    /// Lets in the phone that knows the code, once. Returns the key the phone keeps.
    pub fn pair(&mut self, typed: &str, name: &str, now: i64) -> Option<String> {
        let typed: String = typed.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_ascii_uppercase();
        let code = self.code.as_mut()?;
        if now > code.until {
            self.code = None;
            return None;
        }
        if typed != code.text {
            code.tries += 1;
            if code.tries >= CODE_TRIES {
                self.code = None;
            }
            return None;
        }
        self.code = None;
        let key = new_key();
        let name: String = name.chars().filter(|c| !c.is_control()).take(40).collect();
        let id = hash(&key)[..12].to_string();
        self.list.push(Device { id, name, hash: hash(&key), added: now, seen: now });
        self.save().ok()?;
        Some(key)
    }

    /// The paired phone holding this key.
    pub fn check(&mut self, key: &str, now: i64) -> Option<Device> {
        let h = hash(key);
        let d = self.list.iter_mut().find(|d| d.hash == h)?;
        // Written at most once a minute: the phone asks every few seconds.
        let stale = now - d.seen > 60_000;
        if stale {
            d.seen = now;
        }
        let found = d.clone();
        if stale {
            let _ = self.save();
        }
        Some(found)
    }

    fn pin_file(&self) -> PathBuf {
        self.file.with_file_name("pin.json")
    }

    fn pin(&self) -> Option<Pin> {
        std::fs::read_to_string(self.pin_file()).ok().and_then(|t| serde_json::from_str(&t).ok())
    }

    pub fn has_pin(&self) -> bool {
        self.pin().is_some()
    }

    /// 4 to 8 digits. Every phone has to type the new one.
    pub fn set_pin(&mut self, pin: &str) -> Result<(), String> {
        if !(4..=8).contains(&pin.len()) || !pin.bytes().all(|b| b.is_ascii_digit()) {
            return Err("bad-pin".into());
        }
        let salt = new_key();
        let p = Pin { hash: hash(&format!("{salt}{pin}")), salt };
        let file = self.pin_file();
        file.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|_| std::fs::write(file, serde_json::to_string(&p).unwrap_or_default())).map_err(|e| e.to_string())?;
        self.open.clear();
        Ok(())
    }

    pub fn unlocked(&self, id: &str, now: i64) -> bool {
        self.open.get(id).map_or(false, |(until, _)| now < *until)
    }

    pub fn unlock(&mut self, id: &str, pin: &str, now: i64) -> Unlock {
        let Some(p) = self.pin() else { return Unlock::NoPin };
        let entry = self.open.entry(id.to_string()).or_default();
        if hash(&format!("{}{pin}", p.salt)) == p.hash {
            *entry = (now + UNLOCKED_MS, 0);
            return Unlock::Ok;
        }
        entry.1 += 1;
        if entry.1 >= PIN_TRIES {
            self.open.remove(id);
            let _ = self.revoke(id);
            return Unlock::Removed;
        }
        Unlock::Wrong
    }

    pub fn revoke(&mut self, id: &str) -> std::io::Result<()> {
        self.list.retain(|d| d.id != id);
        self.save()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_lets_one_phone_in_once_and_a_revoked_phone_is_out() {
        let dir = tempfile::tempdir().unwrap();
        let mut d = Devices::load(dir.path());
        assert!(d.pair("", "x", 0).is_none(), "no code was made");
        let code = d.new_code(1000);
        let key = d.pair(&code.to_lowercase(), "iPhone", 2000).unwrap();
        assert!(d.pair(&code, "again", 3000).is_none(), "a code works once");
        let id = d.check(&key, 4000).unwrap().id;
        assert!(d.check("something else", 4000).is_none());
        // Kept across a restart, and only as a hash.
        assert!(!std::fs::read_to_string(dir.path().join("devices.json")).unwrap().contains(&key));
        let mut again = Devices::load(dir.path());
        assert!(again.check(&key, 5000).is_some());
        again.revoke(&id).unwrap();
        assert!(again.check(&key, 6000).is_none());
        assert!(Devices::load(dir.path()).list().is_empty());
    }

    #[test]
    fn the_pin_unlocks_for_a_while_and_guessing_removes_the_phone() {
        let dir = tempfile::tempdir().unwrap();
        let mut d = Devices::load(dir.path());
        let code = d.new_code(0);
        let key = d.pair(&code, "phone", 1).unwrap();
        let id = d.check(&key, 2).unwrap().id;
        assert_eq!(d.unlock(&id, "1234", 3), Unlock::NoPin);
        assert!(d.set_pin("12").is_err() && d.set_pin("12a4").is_err());
        d.set_pin("2580").unwrap();
        assert!(!std::fs::read_to_string(dir.path().join("pin.json")).unwrap().contains("2580"));
        assert_eq!(d.unlock(&id, "0000", 3), Unlock::Wrong);
        assert_eq!(d.unlock(&id, "2580", 4), Unlock::Ok);
        assert!(d.unlocked(&id, 5) && !d.unlocked(&id, 4 + UNLOCKED_MS));
        d.set_pin("9999").unwrap();
        assert!(!d.unlocked(&id, 5), "a new PIN locks the phone again");
        for _ in 1..PIN_TRIES {
            assert_eq!(d.unlock(&id, "0000", 6), Unlock::Wrong);
        }
        assert_eq!(d.unlock(&id, "0000", 6), Unlock::Removed);
        assert!(d.check(&key, 7).is_none());
    }

    #[test]
    fn an_old_or_guessed_at_code_stops_working() {
        let dir = tempfile::tempdir().unwrap();
        let mut d = Devices::load(dir.path());
        let code = d.new_code(0);
        assert!(d.pair(&code, "late", CODE_MS + 1).is_none());
        let code = d.new_code(0);
        for _ in 0..CODE_TRIES {
            assert!(d.pair("WRONG", "guess", 1).is_none());
        }
        assert!(d.pair(&code, "right, too late", 2).is_none());
    }
}
