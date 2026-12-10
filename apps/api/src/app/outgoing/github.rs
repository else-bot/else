//! Where a GitHub draft lands, and how the bot posts it. GitHub has no
//! token-authenticated upload for issue attachments, so images are committed
//! to a branch of the same repository and linked from there: they render
//! for exactly the people who can see the repository.

use super::DraftFile;

/// The branch that holds a repository's posted images.
pub const BRANCH: &str = "else-attachments";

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
            !part.is_empty()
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
                "POST {api}/{repo}/issues with the body's first line, without a leading #, as \
                 title and the rest as body"
            ),
            Self::Comment { repo, number } => {
                format!("POST {api}/{repo}/issues/{number}/comments with the body")
            }
            Self::Description { repo, number } => {
                format!("PATCH {api}/{repo}/issues/{number} with the body")
            }
        }
    }

    /// How to post an approved draft carrying `files` to this target from
    /// the bot's computer.
    pub fn steps(&self, files: &[DraftFile]) -> String {
        let repo = self.repo();
        let mut steps = String::from(
            "It is a GitHub post: also pass github with the GitHub MCP's id on that \
             computer_run, and in its one command ",
        );
        if !files.is_empty() {
            let commits = files
                .iter()
                .map(|file| {
                    let path = path(file);
                    format!(
                        "{} as {path}, linked as https://github.com/{repo}/blob/{BRANCH}/{path}?raw=true",
                        file.staged_path()
                    )
                })
                .collect::<Vec<_>>()
                .join("; ");
            steps.push_str(&format!(
                "commit {commits} to branch {BRANCH} of {repo} (fetch it, or create it as an \
                 orphan branch; push no other branch). In the body, replace each image link to \
                 a file's name with its link, and append ![name](link) for any file it does not \
                 link. Then "
            ));
        }
        steps.push_str(&format!(
            "{} using $ELSE_GITHUB_TOKEN as a Bearer token.",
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
    use uuid::Uuid;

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
        for bad in [
            "else",
            "else-bot/",
            "/else",
            "a/b/c",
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
    fn steps_link_each_image_from_the_target_repository_branch() {
        let file = DraftFile {
            id: Uuid::nil(),
            name: "card.png".into(),
            media_type: "image/png".into(),
            size: 10,
            sha256: "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef".into(),
        };
        let target = Target::parse("else-bot/else#860").unwrap();
        assert_eq!(
            target.steps(&[file]),
            "It is a GitHub post: also pass github with the GitHub MCP's id on that \
             computer_run, and in its one command commit \
             ~/work/.attachments/00000000-0000-0000-0000-000000000000/card.png as \
             0123456789abcdef.png, linked as \
             https://github.com/else-bot/else/blob/else-attachments/0123456789abcdef.png?raw=true \
             to branch else-attachments of else-bot/else (fetch it, or create it as an orphan \
             branch; push no other branch). In the body, replace each image link to a file's \
             name with its link, and append ![name](link) for any file it does not link. Then \
             POST https://api.github.com/repos/else-bot/else/issues/860/comments with the body \
             using $ELSE_GITHUB_TOKEN as a Bearer token."
        );
        assert_eq!(
            Target::parse("a/b").unwrap().steps(&[]),
            "It is a GitHub post: also pass github with the GitHub MCP's id on that \
             computer_run, and in its one command POST https://api.github.com/repos/a/b/issues \
             with the body's first line, without a leading #, as title and the rest as body \
             using $ELSE_GITHUB_TOKEN as a Bearer token."
        );
    }
}
