//! The tools added after the first five (Gemini CLI, Qwen Code, Cline, Roo Code, Copilot CLI, Cursor,
//! OpenCode, Goose, Amp). Each has its own reader file; this ties them to the rest of the app.
use super::common::{GroupCache, SessionCache, Turn};
use super::{amp, cline, copilot, cursor, gemini_cli, goose, grok, hermes, mimo, minimax, muse, opencode, openclaw, windsurf};
use crate::model::{Session, ToolId};
use crate::safe_fs::SafeFs;
use anyhow::Result;
use std::path::{Path, PathBuf};

pub fn all_roots(home: &Path) -> Vec<PathBuf> {
    [gemini_cli::roots(home), cline::roots(home), copilot::roots(home), cursor::roots(home), opencode::roots(home), goose::roots(home), amp::roots(home), minimax::roots(home), mimo::roots(home), muse::roots(home), windsurf::roots(home), openclaw::roots(home), hermes::roots(home), grok::roots(home)].concat()
}

/// One tool failing must not hide the others: failures become warnings.
pub fn read_all(fs: &SafeFs, home_dir: &Path, home: &str, files: &mut SessionCache, groups: &mut GroupCache, warnings: &mut Vec<String>) -> Vec<Session> {
    let mut out = vec![];
    macro_rules! run {
        ($name:expr, $m:ident) => {
            match $m::read(fs, home_dir, home, files, groups) {
                Ok(v) => out.extend(v),
                Err(e) => warnings.push(format!("{}: {e}", $name)),
            }
        };
    }
    run!("Gemini CLI", gemini_cli);
    run!("Cline", cline);
    run!("Copilot CLI", copilot);
    run!("Cursor", cursor);
    run!("OpenCode", opencode);
    run!("Goose", goose);
    run!("Amp", amp);
    run!("MiniMax Code", minimax);
    run!("MiMo Code", mimo);
    run!("Muse Code", muse);
    run!("Windsurf", windsurf);
    run!("OpenClaw", openclaw);
    run!("Hermes Agent", hermes);
    run!("Grok Build", grok);
    out
}

pub fn handles(tool: ToolId) -> bool {
    matches!(tool, ToolId::GeminiCli | ToolId::Qwen | ToolId::Cline | ToolId::Roo | ToolId::Copilot | ToolId::Cursor | ToolId::OpenCode | ToolId::Goose | ToolId::Amp | ToolId::MiniMax | ToolId::Mimo | ToolId::Muse | ToolId::Windsurf | ToolId::OpenClaw | ToolId::Hermes | ToolId::Grok)
}

pub fn turns(fs: &SafeFs, s: &Session) -> Result<Vec<Turn>> {
    match s.tool {
        ToolId::GeminiCli | ToolId::Qwen => gemini_cli::turns(fs, s),
        ToolId::Cline | ToolId::Roo => cline::turns(fs, s),
        ToolId::Copilot => copilot::turns(fs, s),
        ToolId::Cursor => cursor::turns(fs, s),
        ToolId::OpenCode => opencode::turns(fs, s),
        ToolId::Goose => goose::turns(fs, s),
        ToolId::Amp => amp::turns(fs, s),
        ToolId::MiniMax => minimax::turns(fs, s),
        ToolId::Mimo => mimo::turns(fs, s),
        ToolId::Muse => muse::turns(fs, s),
        ToolId::Windsurf => windsurf::turns(fs, s),
        ToolId::OpenClaw => openclaw::turns(fs, s),
        ToolId::Hermes => hermes::turns(fs, s),
        ToolId::Grok => grok::turns(fs, s),
        _ => Ok(vec![]),
    }
}

pub fn resume(tool: ToolId, id: &str) -> Option<String> {
    match tool {
        ToolId::GeminiCli | ToolId::Qwen => gemini_cli::resume(tool, id),
        ToolId::Cline | ToolId::Roo => cline::resume(tool, id),
        ToolId::Copilot => copilot::resume(tool, id),
        ToolId::Cursor => cursor::resume(tool, id),
        ToolId::OpenCode => opencode::resume(tool, id),
        ToolId::Goose => goose::resume(tool, id),
        ToolId::Amp => amp::resume(tool, id),
        ToolId::MiniMax => minimax::resume(tool, id),
        ToolId::Mimo => mimo::resume(tool, id),
        ToolId::Muse => muse::resume(tool, id),
        ToolId::Windsurf => windsurf::resume(tool, id),
        ToolId::OpenClaw => openclaw::resume(tool, id),
        ToolId::Hermes => hermes::resume(tool, id),
        ToolId::Grok => grok::resume(tool, id),
        _ => None,
    }
}
