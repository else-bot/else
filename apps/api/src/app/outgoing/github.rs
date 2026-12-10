//! Where a GitHub draft lands, and how the bot posts it. GitHub has no
//! token-authenticated upload for issue attachments, so images are committed
//! to a branch of the same repository and linked from there: they render
//! for exactly the people who can see the repository.

use serde_json::json;
use uuid::Uuid;

use super::DraftFile;

/// The branch that holds a repository's posted images.
pub const BRANCH: &str = "else-attachments";

/// GitHub's limit on an issue title, in characters.
const MAX_TITLE: usize = 256;

/// What a GitHub draft's destination names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// A new issue; the body's first line is its title.
    Issue { repo: String },
    /// A comment on issue or pull request `number`.
    Comment { repo: String, number: u64 },
    /// The description of issue or pull request `number`, replaced.
    Description { repo: String, number: u64 },
}

pub const DESTINATION: &str = "a GitHub destination is OWNER/REPO for a new issue, OWNER/REPO#N \
     for a comment on issue or pull request N, or OWNER/REPO#N description to replace its \
     description";

impl Target {
    pub fn parse(destination: &str) -> Option<Self> {
        let (repo, rest) = match destination.split_once('#') {
            Some((repo, rest)) => (repo, Some(rest)),
            None => (destination, None),
        };
        let (owner, name) = repo.split_once('/')?;
        let valid = |part: &str| {
            !part.chars().all(|c| c == '.')
                && part
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        };
        if !valid(owner) || !valid(name) {
            return None;
        }
        let repo = repo.to_owned();
        let Some(rest) = rest else {
            return Some(Self::Issue { repo });
        };
        let (number, description) = match rest.split_once(' ') {
            Some((number, "description")) => (number, true),
            Some(_) => return None,
            None => (rest, false),
        };
        let number = number.parse().ok().filter(|n| *n > 0)?;
        Some(if description {
            Self::Description { repo, number }
        } else {
            Self::Comment { repo, number }
        })
    }

    /// Refuse a body this target cannot post: a new issue takes its title
    /// from the first line.
    pub fn check(&self, body: &str) -> Result<(), &'static str> {
        let Self::Issue { .. } = self else {
            return Ok(());
        };
        let title = body
            .lines()
            .next()
            .unwrap_or_default()
            .trim_start_matches(['#', ' '])
            .trim();
        if title.is_empty() || title.chars().count() > MAX_TITLE {
            return Err(
                "a new GitHub issue takes its title from the body's first line, \
                 which must hold 1 to 256 characters after any leading # marks",
            );
        }
        Ok(())
    }

    fn repo(&self) -> &str {
        match self {
            Self::Issue { repo } | Self::Comment { repo, .. } | Self::Description { repo, .. } => {
                repo
            }
        }
    }

    /// The REST call that posts the body.
    fn post(&self) -> String {
        let api = "https://api.github.com/repos";
        match self {
            Self::Issue { repo } => format!(
                "POST {api}/{repo}/issues with title set to the body's first line without its \
                 leading # marks, and body set to the rest"
            ),
            Self::Comment { repo, number } => {
                format!("POST {api}/{repo}/issues/{number}/comments with the body")
            }
            Self::Description { repo, number } => {
                format!("PATCH {api}/{repo}/issues/{number} with the body")
            }
        }
    }

    /// How to send approved draft `id`, carrying `files`, to this target.
    /// Only the bot's computer holds the GitHub sign-in, so it is the one
    /// route.
    pub fn steps(&self, id: Uuid, files: &[DraftFile]) -> String {
        let repo = self.repo();
        let mut steps = format!(
            "Send exactly this GitHub post now, once, with computer_run declared effect \
             external, approved_draft \"{id}\", and github set to the GitHub MCP's id; never \
             start_draft_send, because only your computer gets the sign-in. In that one \
             command, "
        );
        if files.is_empty() {
            steps.push_str("drop any image link to a local file name from the body, then ");
        } else {
            let images: Vec<_> = files
                .iter()
                .map(|file| {
                    let path = path(file);
                    json!({
                        "file": file.staged_path(),
                        "name": file.name,
                        "commit_as": path,
                        "link": format!("https://github.com/{repo}/blob/{BRANCH}/{path}?raw=true"),
                    })
                })
                .collect();
            steps.push_str(&format!(
                "commit each image's file as its commit_as on branch {BRANCH} of {repo} (fetch \
                 it, or create it as an orphan branch; push no other branch): {}. If the push \
                 fails, post nothing and report failed. In the body, replace each image link to \
                 an image's name with its link, and append ![name](link) for any image it does \
                 not link. Then ",
                serde_json::Value::from(images)
            ));
        }
        steps.push_str(&format!(
            "{} using $ELSE_GITHUB_TOKEN as a Bearer token. Then call report_draft_send.",
            self.post()
        ));
        steps
    }
}

/// An image's path on the branch: named by its bytes, so a retry or a
/// repeated image reuses one file and a new one never overwrites another.
fn path(file: &DraftFile) -> String {
    let extension = match file.media_type.as_str() {
        "image/jpeg" => "jpg",
        "image/gif" => "gif",
        "image/webp" => "webp",
        _ => "png",
    };
    format!("{}.{extension}", &file.sha256[..16])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn destinations_parse_into_targets() {
        let repo = || "else-bot/else".to_owned();
        assert_eq!(
            Target::parse("else-bot/else"),
            Some(Target::Issue { repo: repo() })
        );
        assert_eq!(
            Target::parse("else-bot/else#860"),
            Some(Target::Comment {
                repo: repo(),
                number: 860
            })
        );
        assert_eq!(
            Target::parse("else-bot/else#861 description"),
            Some(Target::Description {
                repo: repo(),
                number: 861
            })
        );
        assert_eq!(
            Target::parse("a/.github"),
            Some(Target::Issue {
                repo: "a/.github".into()
            })
        );
        for bad in [
            "else",
            "else-bot/",
            "/else",
            "a/b/c",
            "../..",
            "a/..",
            "else-bot/else#",
            "else-bot/else#0",
            "else-bot/else#x",
            "else-bot/else#1 body",
            "https://github.com/else-bot/else",
        ] {
            assert_eq!(Target::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_new_issue_needs_a_title_line() {
        let issue = Target::parse("a/b").unwrap();
        assert_eq!(issue.check("## Card is blank\n\nDetails"), Ok(()));
        assert!(issue.check("##\nDetails").is_err());
        assert!(issue.check(&"x".repeat(257)).is_err());
        let comment = Target::parse("a/b#1").unwrap();
        assert_eq!(comment.check(&"x".repeat(257)), Ok(()));
    }

    #[test]
    fn steps_link_each_image_from_the_target_repository_branch() {
        let file = DraftFile {
            id: Uuid::nil(),
            name: "card \"1\".png".into(),
            media_type: "image/png".into(),
            size: 10,
            sha256: "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef".into(),
        };
        let target = Target::parse("else-bot/else#860").unwrap();
        assert_eq!(
            target.steps(Uuid::nil(), &[file]),
            "Send exactly this GitHub post now, once, with computer_run declared effect \
             external, approved_draft \"00000000-0000-0000-0000-000000000000\", and github set \
             to the GitHub MCP's id; never start_draft_send, because only your computer gets \
             the sign-in. In that one command, commit each image's file as its commit_as on \
             branch else-attachments of else-bot/else (fetch it, or create it as an orphan \
             branch; push no other branch): \
             [{\"file\":\"~/work/.attachments/00000000-0000-0000-0000-000000000000/card \\\"1\\\".png\",\
             \"name\":\"card \\\"1\\\".png\",\"commit_as\":\"0123456789abcdef.png\",\
             \"link\":\"https://github.com/else-bot/else/blob/else-attachments/0123456789abcdef.png?raw=true\"}]. \
             If the push fails, post nothing and report failed. In the body, replace each image \
             link to an image's name with its link, and append ![name](link) for any image it \
             does not link. Then POST \
             https://api.github.com/repos/else-bot/else/issues/860/comments with the body using \
             $ELSE_GITHUB_TOKEN as a Bearer token. Then call report_draft_send."
        );
        assert_eq!(
            Target::parse("a/b#2 description")
                .unwrap()
                .steps(Uuid::nil(), &[]),
            "Send exactly this GitHub post now, once, with computer_run declared effect \
             external, approved_draft \"00000000-0000-0000-0000-000000000000\", and github set \
             to the GitHub MCP's id; never start_draft_send, because only your computer gets \
             the sign-in. In that one command, drop any image link to a local file name from \
             the body, then PATCH https://api.github.com/repos/a/b/issues/2 with the body using \
             $ELSE_GITHUB_TOKEN as a Bearer token. Then call report_draft_send."
        );
    }
}
