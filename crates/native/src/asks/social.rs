//! A bot asking for a Telegram, Discord or WhatsApp connection: what the
//! card says and sends.

use std::sync::Arc;
use std::time::Duration;

use else_client::api::socials::PairingTarget;
use else_wire::socials::{Connection, ConnectionState, Pairing, PairingView, Provider};
use nsh_core::prelude::*;
use uuid::Uuid;

use crate::api::{Client, ClientError};

/// A bot token typed for the setup. It never prints, even in a debug log.
#[derive(Clone, PartialEq)]
pub struct Token(pub String);

impl std::fmt::Debug for Token {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Token(..)")
    }
}

/// How the card settles the setup. Both are safe to repeat: the server
/// returns the settled setup again for the same connection.
#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    /// Finish with this connection.
    Use(Uuid),
    Cancel,
}

impl Step {
    /// Sends the step for setup `id`.
    pub async fn send(self, client: Arc<Client>, id: Uuid) -> Result<(), ClientError> {
        match self {
            Step::Use(connection) => client.complete_social_setup(id, connection, None).await,
            Step::Cancel => client.cancel_social_setup(id).await,
        }
    }
}

/// Creates the connection for setup `id` with `token`. Derived from the
/// setup and the token, the request ID makes the same token sent again,
/// even from a reopened card, return the connection an earlier try made.
pub async fn connect(
    client: Arc<Client>,
    id: Uuid,
    provider: Provider,
    Token(token): Token,
) -> Result<Connection, ClientError> {
    let request_id = Uuid::new_v5(&id, token.as_bytes());
    client.connect_social(provider, token, request_id).await
}

/// The server's connections of `provider`.
pub async fn existing(
    client: Arc<Client>,
    provider: Provider,
) -> Result<Vec<Connection>, ClientError> {
    client.social_connections().await.map(|all| {
        all.into_iter()
            .filter(|c| c.provider == provider)
            .collect::<Vec<Connection>>()
    })
}

/// The bot is already connected under another request: the card lists it
/// so the owner can use it.
pub fn is_conflict(error: &ClientError) -> bool {
    error.code() == Some("social_conflict")
}

/// The card's eyebrow.
pub fn eyebrow(provider: Provider) -> &'static str {
    match provider {
        Provider::WhatsApp => "LINK WHATSAPP",
        _ => "CONNECT A BOT ACCOUNT",
    }
}

/// "Use Ops (@ops_bot)"; "Resume Ops" for a paused bot, which choosing
/// resumes.
pub fn use_label(connection: &Connection) -> String {
    if connection.state == ConnectionState::Paused {
        return format!("Resume {}", connection.display_name);
    }
    match &connection.username {
        Some(user) => format!("Use {} (@{user})", connection.display_name),
        None => format!("Use {}", connection.display_name),
    }
}

/// How to scan the WhatsApp code.
pub const SCAN_HELP: &str = "In WhatsApp on the phone that has your account, open Settings → Linked devices → Link a device, then scan this code.";

/// Follows a WhatsApp pairing, a setup card's or a signed-out connection's
/// (`target`): the server answers once it changed past the revision shown. `show` gets each state and
/// returns false once no one shows it; `failed` gets why a call failed (or
/// none once one works), with the same answer. A failed call starts the
/// pairing again after three seconds.
pub async fn follow_pairing(
    client: Arc<Client>,
    target: PairingTarget,
    show: impl Fn(Pairing) -> bool,
    failed: impl Fn(Option<String>) -> bool,
) {
    let mut next: Result<PairingView, ClientError> =
        client.clone().start_social_pairing(target).await;
    loop {
        match next {
            Ok(view) => {
                failed(None);
                let finished = view.pairing.finished();
                if !show(view.pairing) || finished {
                    return;
                }
                next = client.clone().social_pairing(target, view.revision).await;
            }
            Err(err) => {
                if !failed(Some(err.to_string())) {
                    return;
                }
                timer(Duration::from_secs(3)).await;
                next = client.clone().start_social_pairing(target).await;
            }
        }
    }
}

/// `code` as a QR code's SVG, with its quiet zone.
pub fn qr(code: &str) -> Option<String> {
    Some(
        qrcode::QrCode::new(code.as_bytes())
            .ok()?
            .render::<qrcode::render::svg::Color>()
            .min_dimensions(220, 220)
            .quiet_zone(true)
            .build(),
    )
}

/// The props of [`QrCode`].
#[derive(Debug, Clone, PartialEq, Props)]
pub struct QrCodeProps {
    /// What the code holds.
    pub code: Prop<SharedString>,
    /// Its width and height, in points.
    #[prop(default = 220.0)]
    pub size: Prop<f32>,
}

/// A QR code, black on white with its quiet zone, named for screen readers
/// as WhatsApp's pairing code.
#[component]
pub fn QrCode(props: QrCodeProps) -> impl IntoElement {
    svg(move || nsh_core::element::ImageSrc::svg_markup(&qr(&props.code.get()).unwrap_or_default()))
        .size(move || px(props.size.get()))
        .rounded(px(8.0))
        .bg(rgb(0xffffff))
        .label("WhatsApp pairing code")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_token_never_prints() {
        assert_eq!(format!("{:?}", Token("123:abc".into())), "Token(..)");
    }

    #[test]
    fn a_code_draws_as_svg() {
        let markup = qr("2@abc,def").expect("a code");
        assert!(markup.contains("<svg"));
    }

    #[test]
    fn a_paused_bot_is_offered_as_resume() {
        let mut ops = Connection {
            id: Uuid::nil(),
            provider: Provider::Telegram,
            remote_id: "1".into(),
            display_name: "Ops".into(),
            username: Some("ops_bot".into()),
            state: ConnectionState::Active,
            health: else_wire::socials::Health::Connected,
            generation: 1,
            instructions: String::new(),
            message_content: false,
        };
        assert_eq!(use_label(&ops), "Use Ops (@ops_bot)");
        ops.state = ConnectionState::Paused;
        assert_eq!(use_label(&ops), "Resume Ops");
    }

    #[test]
    fn eyebrows() {
        assert_eq!(eyebrow(Provider::WhatsApp), "LINK WHATSAPP");
        assert_eq!(eyebrow(Provider::Telegram), "CONNECT A BOT ACCOUNT");
    }
}
