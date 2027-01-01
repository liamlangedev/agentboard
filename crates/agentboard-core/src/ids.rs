//! Stable internal identifiers. Format: `<prefix>-<10 lowercase base32 chars>`.
//! IDs are the only identifiers used for sessions, branches and paths, so they
//! are validated strictly before being used anywhere outside the database.

use crate::error::{AbError, AbResult};
use rand::Rng;

const ALPHABET: &[u8] = b"0123456789abcdefghjkmnpqrstvwxyz"; // Crockford-ish, no i l o u
const LEN: usize = 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IdKind {
    Project,
    Task,
    Run,
    Decision,
    Repo,
    Request,
    Report,
    Message,
    Advisory,
    Note,
    Candidate,
    Knowledge,
    Compass,
    Block,
}

impl IdKind {
    pub fn prefix(self) -> &'static str {
        match self {
            IdKind::Project => "p",
            IdKind::Task => "t",
            IdKind::Run => "r",
            IdKind::Decision => "d",
            IdKind::Repo => "g",
            IdKind::Request => "q",
            IdKind::Report => "b",
            IdKind::Message => "m",
            IdKind::Advisory => "o",
            IdKind::Note => "n",
            IdKind::Candidate => "c",
            IdKind::Knowledge => "k",
            IdKind::Compass => "e",
            IdKind::Block => "u",
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            IdKind::Project => "project",
            IdKind::Task => "task",
            IdKind::Run => "run",
            IdKind::Decision => "decision",
            IdKind::Repo => "repository",
            IdKind::Request => "start request",
            IdKind::Report => "report",
            IdKind::Message => "message",
            IdKind::Advisory => "advisory session",
            IdKind::Note => "note",
            IdKind::Candidate => "candidate",
            IdKind::Knowledge => "knowledge node",
            IdKind::Compass => "compass entry",
            IdKind::Block => "block",
        }
    }
}

pub fn new_id(kind: IdKind) -> String {
    let mut rng = rand::rng();
    let body: String = (0..LEN)
        .map(|_| ALPHABET[rng.random_range(0..ALPHABET.len())] as char)
        .collect();
    format!("{}-{}", kind.prefix(), body)
}

/// Validate that `s` is a syntactically valid id of `kind`. Safe to embed in
/// file names, tmux session names and git branch names afterwards.
pub fn check_id(kind: IdKind, s: &str) -> AbResult<()> {
    let prefix = kind.prefix();
    let ok = s.len() == prefix.len() + 1 + LEN
        && s.starts_with(prefix)
        && s.as_bytes()[prefix.len()] == b'-'
        && s[prefix.len() + 1..].bytes().all(|b| ALPHABET.contains(&b));
    if ok {
        Ok(())
    } else {
        Err(AbError::Invalid(format!(
            "'{}' is not a valid {} id (expected {}-xxxxxxxxxx)",
            s.chars().take(40).collect::<String>(),
            kind.name(),
            prefix
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn roundtrip() {
        for k in [IdKind::Project, IdKind::Task, IdKind::Run] {
            let id = new_id(k);
            check_id(k, &id).unwrap();
        }
        assert!(check_id(IdKind::Task, "t-abc").is_err());
        assert!(check_id(IdKind::Task, "t-abcdefghi;").is_err());
        assert!(check_id(IdKind::Task, "p-0123456789").is_err());
        assert!(check_id(IdKind::Task, "t-$(rm -rf)").is_err());
    }
}
