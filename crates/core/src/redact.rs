use once_cell::sync::Lazy;
use regex::Regex;

static RULES: Lazy<Vec<(Regex, &'static str)>> = Lazy::new(|| {
    let r = |p: &str, s: &'static str| (Regex::new(p).unwrap(), s);
    vec![
        r(r"sk-[A-Za-z0-9_-]{12,}", "[key]"),
        r(r"gh[pousr]_[A-Za-z0-9]{20,}", "[key]"),
        r(r"AIza[0-9A-Za-z_-]{20,}", "[key]"),
        r(r"xox[abpr]-[A-Za-z0-9-]{10,}", "[key]"),
        r(r"eyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_.-]+", "[token]"),
        r(r"(?i)\b(password|passwd|api[_-]?key|token|secret)(\s*[:=]\s*)\S+", "${1}${2}[hidden]"),
        r(r"[\w.+-]+@[\w-]+\.[\w.-]+", "[email]"),
    ]
});

static BLANKS: Lazy<Regex> = Lazy::new(|| Regex::new(r"\n{3,}").unwrap());
static TRAIL: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?m)[ \t]+$").unwrap());
static WS: Lazy<Regex> = Lazy::new(|| Regex::new(r"\s+").unwrap());

#[derive(Default, Clone, Copy)]
pub struct RedactOpts<'a> {
    pub home: Option<&'a str>,
    pub max_length: Option<usize>,
    pub keep_lines: bool,
}

/// Removes things that look like secrets or contact details, replaces the home folder with `~`,
/// collapses whitespace (or only extra blank lines, with `keep_lines`) and shortens the text.
pub fn redact(text: &str, opts: RedactOpts) -> String {
    let mut t = text.to_string();
    if let Some(home) = opts.home.filter(|h| !h.is_empty()) {
        let escaped = regex::escape(home).replace(r"\\", r"[\\/]");
        if let Ok(re) = Regex::new(&format!("(?i){escaped}")) {
            t = re.replace_all(&t, "~").into_owned();
        }
    }
    for (re, sub) in RULES.iter() {
        t = re.replace_all(&t, *sub).into_owned();
    }
    t = if opts.keep_lines {
        let n = t.replace("\r\n", "\n").replace('\r', "\n");
        let n = TRAIL.replace_all(&n, "");
        BLANKS.replace_all(&n, "\n\n").trim().to_string()
    } else {
        WS.replace_all(&t, " ").trim().to_string()
    };
    let max = opts.max_length.unwrap_or(300);
    if t.chars().count() > max {
        let cut: String = t.chars().take(max.saturating_sub(1)).collect();
        format!("{cut}…")
    } else {
        t
    }
}

/// Shorthand: redact with the home folder and the default length.
pub fn redact_home(text: &str, home: &str) -> String {
    redact(text, RedactOpts { home: Some(home), ..Default::default() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hides_secrets_and_email() {
        let s = redact("key sk-abcdefghijklmnop mail a.b@c.io password: hunter2", RedactOpts::default());
        assert!(!s.contains("abcdefghijklmnop"));
        assert!(s.contains("[email]"));
        assert!(s.contains("password: [hidden]"));
    }

    #[test]
    fn replaces_home_with_tilde() {
        let s = redact(r"open C:\Users\alice\Desktop\x and C:\Users\alice/y", RedactOpts { home: Some(r"C:\Users\alice"), ..Default::default() });
        assert!(s.starts_with("open ~"));
        assert!(!s.contains("alice"));
    }

    #[test]
    fn truncates() {
        let s = redact(&"a ".repeat(500), RedactOpts { max_length: Some(10), ..Default::default() });
        assert_eq!(s.chars().count(), 10);
        assert!(s.ends_with('…'));
    }
}
