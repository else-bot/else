//! The version gate CLIs share.

/// Whether `version` (`2.5.1`, or `2.6.0-beta.1 (build)`) is at least
/// `min`, comparing three numeric parts and ignoring a pre-release, build
/// or trailing note.
pub fn at_least(version: &str, min: &str) -> bool {
    let numbers = |version: &str| {
        let core = version
            .trim()
            .split(['-', '+', ' '])
            .next()
            .unwrap_or_default();
        let parts: Result<Vec<u32>, _> = core.split('.').map(str::parse).collect();
        parts.ok().filter(|parts| parts.len() == 3)
    };
    numbers(version).is_some_and(|parts| Some(parts) >= numbers(min))
}
