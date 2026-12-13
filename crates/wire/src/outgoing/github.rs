/// What a GitHub draft's destination names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GitHubTarget {
    /// A new issue; the body's first line is its title.
    Issue { repo: String },
    /// A comment on issue or pull request `number`.
    Comment { repo: String, number: u64 },
    /// The description of issue or pull request `number`, replaced.
    Description { repo: String, number: u64 },
}

impl GitHubTarget {
    pub const DESTINATION: &'static str = "a GitHub destination is OWNER/REPO for a new issue, \
         OWNER/REPO#N for a comment on issue or pull request N, or OWNER/REPO#N description to \
         replace its description";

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

    pub fn repo(&self) -> &str {
        match self {
            Self::Issue { repo } | Self::Comment { repo, .. } | Self::Description { repo, .. } => {
                repo
            }
        }
    }

    /// What the post does, as the owner reads it on its card: a comment and
    /// a replaced description look alike in the API's `OWNER/REPO#N` form.
    pub fn row(&self) -> (&'static str, String) {
        match self {
            Self::Issue { repo } => ("New issue in", repo.clone()),
            Self::Comment { repo, number } => ("Comment on", format!("{repo}#{number}")),
            Self::Description { repo, number } => {
                ("Replaces description of", format!("{repo}#{number}"))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn github_destinations_parse_into_targets() {
        let repo = || "else-bot/else".to_owned();
        assert_eq!(
            GitHubTarget::parse("else-bot/else"),
            Some(GitHubTarget::Issue { repo: repo() })
        );
        assert_eq!(
            GitHubTarget::parse("else-bot/else#860"),
            Some(GitHubTarget::Comment {
                repo: repo(),
                number: 860
            })
        );
        assert_eq!(
            GitHubTarget::parse("else-bot/else#861 description"),
            Some(GitHubTarget::Description {
                repo: repo(),
                number: 861
            })
        );
        assert_eq!(
            GitHubTarget::parse("a/.github"),
            Some(GitHubTarget::Issue {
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
            assert_eq!(GitHubTarget::parse(bad), None, "{bad}");
        }
    }
}
