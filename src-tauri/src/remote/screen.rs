//! Reads the question a tool is waiting on off its terminal screen, the same way the desk does
//! (`choiceOnScreen` in ui/src/desk.ts). A message from the phone must never be typed onto such a
//! question: its Enter would answer it.
use regex::Regex;
use serde::Serialize;
use std::sync::OnceLock;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Choice {
    /// What the tool asks, as it says it: the lines above the answers.
    pub lines: Vec<String>,
    pub options: Vec<String>,
    /// The answer the tool's cursor is on.
    #[serde(skip)]
    pub marked: usize,
}

/// The borders tools draw around what they ask.
fn border(c: char) -> bool {
    c.is_whitespace() || "│┃|╭╮╰╯─━┌┐└┘".contains(c)
}

fn rule(line: &str) -> bool {
    line.chars().count() >= 4 && line.chars().all(|c| border(c) || c == '═')
}

fn option(line: &str) -> Option<(usize, String, bool)> {
    static OPTION: OnceLock<Regex> = OnceLock::new();
    let re = OPTION.get_or_init(|| Regex::new(r"^(?:([❯›>▶➜→●▸])\s*)?(\d)[.)]\s+(\S.{0,100})$").expect("a fixed pattern"));
    let m = re.captures(line)?;
    Some((m[2].parse().ok()?, m[3].trim().to_string(), m.get(1).is_some()))
}

/// A numbered list of answers at the bottom of the screen, one of them under the tool's cursor.
pub fn choice_on_screen(screen: &[String]) -> Option<Choice> {
    let raw: Vec<&str> = screen.iter().map(|l| l.trim_end()).collect();
    let lines: Vec<&str> = raw.iter().map(|l| l.trim_matches(border)).collect();
    let end = lines.iter().rposition(|l| !l.is_empty())? + 1;
    // The answers stand at the bottom; a line or three of hints may follow them.
    let last = (end.saturating_sub(5)..end).rev().find(|i| option(lines[*i]).is_some())?;
    let mut found: Vec<(usize, String, bool)> = vec![];
    // One past the line being looked at.
    let mut i = last + 1;
    // What is left of an answer too long for one line; it is met before the answer it belongs to.
    let mut more = String::new();
    while i > 0 {
        let line = lines[i - 1];
        if let Some(mut o) = option(line) {
            o.1.push_str(&std::mem::take(&mut more));
            found.insert(0, o);
        } else if !line.is_empty() && i > 1 && option(lines[i - 2]).is_some() && !found.is_empty() {
            more = format!(" {}{more}", line.trim());
        } else {
            break;
        }
        i -= 1;
    }
    if found.len() < 2 || found.iter().enumerate().any(|(k, o)| o.0 != k + 1) {
        return None;
    }
    let marked = found.iter().position(|o| o.2)?;
    let mut asked: Vec<String> = vec![];
    for k in (i.saturating_sub(9)..i).rev() {
        if asked.len() >= 6 || rule(raw[k]) {
            break;
        }
        if !lines[k].is_empty() {
            asked.insert(0, lines[k].trim().to_string());
        }
    }
    Some(Choice { lines: asked, options: found.into_iter().map(|o| o.1).collect(), marked })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a terminal of the app would show after these bytes.
    fn shown(bytes: &str) -> Vec<String> {
        let mut p = vt100::Parser::new(40, 120, 0);
        p.process(bytes.as_bytes());
        p.screen().rows(0, 120).collect()
    }

    #[test]
    fn a_permission_question_is_read_off_the_screen() {
        // The same screen as the desk's "permission" scenario.
        let screen = shown("codex ready\r\n> \x1b[?2004h\r\n╭──────────────────────────────╮\r\n│ Bash command                 │\r\n│   npm test                   │\r\n│ Do you want to proceed?      │\r\n│ ❯ 1. Yes                     │\r\n│   2. Yes, and don't ask again│\r\n│   3. No                      │\r\n╰──────────────────────────────╯\r\n  Esc to cancel\r\n");
        let c = choice_on_screen(&screen).unwrap();
        assert_eq!(c.options, ["Yes", "Yes, and don't ask again", "No"]);
        assert_eq!(c.lines, ["Bash command", "npm test", "Do you want to proceed?"]);
    }

    #[test]
    fn a_long_answer_that_wraps_stays_with_its_own_number() {
        let screen = shown("Proceed?\r\n❯ 1. Yes\r\n  2. Yes, and don't ask again for\r\n     npm test commands\r\n  3. No\r\n");
        assert_eq!(choice_on_screen(&screen).unwrap().options, ["Yes", "Yes, and don't ask again for npm test commands", "No"]);
    }

    /// Tools paint with colours and move the cursor instead of writing line after line.
    #[test]
    fn colours_cursor_moves_and_turkish_letters_read_as_on_the_screen() {
        let screen = shown("\x1b[2J\x1b[H\x1b[5;3H\x1b[1;33mÇalıştırılsın mı?\x1b[0m\x1b[6;3H\x1b[36m❯\x1b[0m 1. Evet, şimdi\x1b[7;5H2. Hayır");
        let c = choice_on_screen(&screen).unwrap();
        assert_eq!((c.lines, c.options), (vec!["Çalıştırılsın mı?".to_string()], vec!["Evet, şimdi".to_string(), "Hayır".to_string()]));
        // Once the question is painted over, it is gone.
        assert_eq!(choice_on_screen(&shown("❯ 1. Yes\r\n  2. No\r\n\x1b[2J\x1b[H> ")), None);
    }

    #[test]
    fn a_numbered_answer_or_an_empty_input_box_is_not_a_question() {
        assert_eq!(choice_on_screen(&shown("Here is the plan:\r\n1. Read the code\r\n2. Fix it\r\n\r\n> ")), None);
        assert_eq!(choice_on_screen(&shown("ready\r\n> \x1b[?2004h")), None);
        assert_eq!(choice_on_screen(&shown("")), None);
    }
}
