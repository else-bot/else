//! A bot's request to install a skill: what the card says and what it
//! sends, for the Rust card and TSX alike.

use std::collections::BTreeMap;
use std::fmt;

use else_wire::skills::{SkillFile, SkillScope};
use uuid::Uuid;

use crate::room::size_label;
use crate::session;

/// Keys typed for the skill. They never print, even in a debug log.
#[derive(Clone, PartialEq)]
pub struct Keys(pub BTreeMap<String, String>);

impl fmt::Debug for Keys {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.0.keys()).finish()
    }
}

/// What the card asks of the server: install for `scope`, with keys or
/// without them, or decline.
#[derive(Debug, Clone, PartialEq)]
pub enum Answer {
    Install {
        scope: SkillScope,
        keys: Option<Keys>,
    },
    Decline,
}

impl Answer {
    /// What `answer_skill_install` takes: none declines.
    pub fn approval(self) -> Option<(SkillScope, Option<BTreeMap<String, String>>)> {
        match self {
            Self::Install { scope, keys } => Some((scope, keys.map(|k| k.0))),
            Self::Decline => None,
        }
    }

    /// The install with its keys dropped, once the server accepted it.
    pub fn forget_keys(&mut self) {
        if let Self::Install { keys, .. } = self {
            *keys = None;
        }
    }
}

/// The keys as typed: none at all to add them later, or every one.
pub fn keys(names: &[String], typed: &BTreeMap<String, String>) -> Result<Option<Keys>, String> {
    let filled: BTreeMap<String, String> = names
        .iter()
        .map(|name| (name.clone(), typed.get(name).cloned().unwrap_or_default()))
        .collect();
    if filled.values().all(String::is_empty) {
        return Ok(None);
    }
    if filled.values().any(String::is_empty) {
        return Err("Fill in every key, or leave them all empty to add them later.".into());
    }
    Ok(Some(Keys(filled)))
}

/// The bot's name, as "Only …" and "Install for …" say it.
pub fn bot_name(bot: Uuid) -> String {
    session::bots().with_untracked(|b| {
        b.list
            .iter()
            .find(|it| it.id == bot)
            .map_or_else(|| "this bot".to_owned(), |it| it.name.clone())
    })
}

/// "3 files · 4.2 kB".
pub fn files_line(files: &[SkillFile]) -> String {
    format!(
        "{} {} · {}",
        files.len(),
        if files.len() == 1 { "file" } else { "files" },
        size_label(files.iter().map(|file| file.size).sum())
    )
}

/// "2 scripts runs code on the bot's computer", when it has any.
pub fn scripts_line(files: &[SkillFile]) -> Option<String> {
    let scripts = files.iter().filter(|file| file.script).count();
    (scripts > 0).then(|| {
        format!(
            "{scripts} {} runs code on the bot's computer",
            if scripts == 1 { "script" } else { "scripts" }
        )
    })
}

/// What the install button says: a lost install's resend, or who gets it.
pub fn install_label(scope: SkillScope, resend: bool, bot_name: &str) -> String {
    if resend {
        return "Send the install again".to_owned();
    }
    match scope {
        SkillScope::Bot => format!("Install for {bot_name}"),
        SkillScope::All | SkillScope::Unknown => "Install for all bots".to_owned(),
    }
}

/// The note under the key fields.
pub fn keys_note(secret: &str) -> String {
    format!("Saved as the task secret {secret}. You can leave the keys empty and add them later.")
}

/// A file's value in the review list: its size, and whether it runs code.
pub fn file_detail(file: &SkillFile) -> String {
    let size = size_label(file.size);
    if file.script {
        format!("Runs code · {size}")
    } else {
        size
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_all_or_none() {
        let names = vec!["API_KEY".to_owned(), "API_SECRET".to_owned()];
        let typed = |pairs: &[(&str, &str)]| {
            pairs
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect::<BTreeMap<_, _>>()
        };
        assert_eq!(keys(&names, &typed(&[])), Ok(None));
        assert!(keys(&names, &typed(&[("API_KEY", "a")])).is_err());
        assert_eq!(
            keys(&names, &typed(&[("API_KEY", "a"), ("API_SECRET", "b")])),
            Ok(Some(Keys(typed(&[("API_KEY", "a"), ("API_SECRET", "b")]))))
        );
    }

    #[test]
    fn keys_never_print_their_values() {
        let keys = Keys(BTreeMap::from([(
            "API_KEY".to_owned(),
            "hunter2".to_owned(),
        )]));
        let printed = format!(
            "{:?}",
            Answer::Install {
                scope: SkillScope::All,
                keys: Some(keys),
            }
        );
        assert!(printed.contains("API_KEY"));
        assert!(!printed.contains("hunter2"));
    }

    #[test]
    fn an_accepted_install_forgets_its_keys() {
        let mut answer = Answer::Install {
            scope: SkillScope::Bot,
            keys: Some(Keys(BTreeMap::from([("K".to_owned(), "v".to_owned())]))),
        };
        answer.forget_keys();
        assert_eq!(
            answer,
            Answer::Install {
                scope: SkillScope::Bot,
                keys: None
            }
        );
    }

    #[test]
    fn wording() {
        let file = |size, script| SkillFile {
            path: "x".into(),
            size,
            script,
        };
        assert_eq!(files_line(&[file(1200, false)]), "1 file · 1.2 kB");
        assert_eq!(
            files_line(&[file(10, false), file(20, true)]),
            "2 files · 30 B"
        );
        assert_eq!(scripts_line(&[file(1, false)]), None);
        assert_eq!(
            scripts_line(&[file(1, true)]).as_deref(),
            Some("1 script runs code on the bot's computer")
        );
        assert_eq!(file_detail(&file(840, true)), "Runs code · 840 B");
        assert_eq!(
            install_label(SkillScope::Bot, false, "Ada"),
            "Install for Ada"
        );
        assert_eq!(
            install_label(SkillScope::All, false, "Ada"),
            "Install for all bots"
        );
        assert_eq!(
            install_label(SkillScope::Bot, true, "Ada"),
            "Send the install again"
        );
    }
}
