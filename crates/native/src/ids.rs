//! IDs as TSX passes them: strings.

use uuid::Uuid;

/// `id` as the ID of a `what`, such as a bot; why not when it is none.
pub(crate) fn parse_id(id: &str, what: &str) -> Result<Uuid, String> {
    Uuid::parse_str(id).map_err(|_| format!("{id} is not a {what} id."))
}

/// `key` as a card's key; why not when it is none.
pub(crate) fn card_key(key: &str) -> Result<crate::conversation::AskKey, String> {
    key.parse()
}
