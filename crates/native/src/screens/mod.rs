//! What the chat's side screens show and do, for Rust and TSX screens:
//! searching a chat, reading an email, the tray of what a bot waits on,
//! and where a swiped row comes to rest. Each has its own TSX module.

pub mod mail;
pub mod search;
pub mod swipe;
pub mod waits;
