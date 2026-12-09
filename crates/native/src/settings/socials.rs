//! Settings → Socials: the Telegram and Discord bots and the personal
//! WhatsApp the server is connected to, for any bot to use. Adding a bot by
//! its token, replacing a token or pairing WhatsApp again with a QR code,
//! pausing, and disconnecting.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use else_client::api::socials::PairingTarget;
use else_client::request::Request;
use else_wire::socials::{Connection, ConnectionState, Health, Pairing, Provider};
use nsh_core::prelude::*;
use uuid::Uuid;

use super::{Listing, remove_reconciled};
use crate::asks::social::{self, Token};
use crate::forms;
use crate::scopes::Lease;
use crate::session;

/// How often the list is read again while the pane shows.
const POLL: Duration = Duration::from_secs(10);

/// What the pane sends; one at a time.
#[derive(Debug, Clone, PartialEq)]
enum Op {
    /// A new bot account. The request ID is the form's with the token, so
    /// the same token sent again returns the connection the first made.
    Connect {
        provider: Provider,
        token: Token,
        request_id: Uuid,
    },
    /// A connection's new token; writing it again is the same.
    Replace {
        id: Uuid,
        token: Token,
    },
    Active {
        id: Uuid,
        active: bool,
    },
    Disconnect(Uuid),
}

/// The form under the list.
#[derive(Debug, Clone, PartialEq)]
enum Form {
    Closed,
    /// A token for `provider`: a new connection, or `replacing` one.
    Token {
        provider: Provider,
        replacing: Option<Uuid>,
        /// The form's own ID, which a connect's request ID derives from.
        id: Uuid,
    },
    /// Pairing WhatsApp again for `connection`.
    Pairing {
        connection: Uuid,
        name: String,
        pairing: Option<Pairing>,
        error: Option<String>,
    },
}

/// One connection.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct SocialRow {
    pub id: String,
    /// `"telegram"`, `"discord"` or `"whatsapp"`, for its icon.
    pub provider: String,
    /// "Telegram · Ops".
    pub title: String,
    /// "@ops_bot · active · connected".
    pub detail: String,
    pub paused: bool,
    /// "Pause" or "Resume".
    pub pause_label: String,
    /// "Pair again" or "Replace token".
    pub replace_label: String,
    /// What is wrong with it, each a line in red.
    pub warnings: Vec<String>,
}

/// A provider a bot account can be added for.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct SocialProvider {
    /// What `add` takes.
    pub id: String,
    pub label: String,
    pub description: String,
    /// "Add Telegram"; none for WhatsApp, which a bot connects in chat.
    pub action: Option<String>,
}

/// The WhatsApp pairing, as the form shows it.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct SocialPairing {
    /// `"starting"`, `"code"`, `"paired"`, `"expired"` or `"failed"`.
    pub state: String,
    /// The code to scan, while there is one.
    pub code: Option<String>,
    /// What the form says under it.
    pub message: String,
    /// "Your personal WhatsApp · Pair again".
    pub title: String,
}

/// The token form or the pairing, while it shows.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct SocialForm {
    /// "Telegram · Connect", "Discord · Replace token".
    pub title: String,
    pub help: String,
    pub token_label: String,
    pub portal_label: Option<String>,
    pub portal_url: Option<String>,
    /// "Connect" or "Replace token".
    pub submit_label: String,
    pub pairing: Option<SocialPairing>,
}

/// The Socials pane.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct SocialsState {
    pub loaded: bool,
    pub rows: Vec<SocialRow>,
    pub providers: Vec<SocialProvider>,
    pub form: Option<SocialForm>,
    /// The connection whose disconnect asks to be confirmed.
    pub confirming: Option<String>,
    pub busy: bool,
    pub notice: Option<String>,
    pub problem: Option<String>,
}

pub struct Pane {
    owner: Owner,
    list: Listing<Connection>,
    form: Signal<Form>,
    confirming: Signal<Option<Uuid>>,
    request: Signal<Request<Op>>,
    notice: Signal<Option<String>>,
    /// Advances when a pairing stops following, so its loop ends.
    pairing_run: Rc<Cell<u64>>,
}

impl Pane {
    fn new() -> Self {
        let pane = Self {
            owner: Owner::current(),
            list: Listing::new(),
            form: signal(Form::Closed),
            confirming: signal(None),
            request: signal(Request::Idle),
            notice: signal(None),
            pairing_run: Rc::default(),
        };
        let (list, owner) = (pane.list.clone(), pane.owner);
        spawn(async move {
            loop {
                if let Ok(server) = session::current() {
                    list.reload(owner, server.client.clone().social_connections());
                }
                timer(POLL).await;
            }
        });
        pane
    }

    fn reload(&self) {
        if let Ok(server) = session::current() {
            self.list
                .reload(self.owner, server.client.clone().social_connections());
        }
    }

    fn state(&self) -> SocialsState {
        let request = self.request.get();
        let form = self.form.get();
        self.list.load.with(|load| SocialsState {
            loaded: load.items().is_some(),
            rows: load.items().unwrap_or_default().iter().map(row).collect(),
            providers: providers(),
            form: shown_form(&form, load.items().unwrap_or_default()),
            confirming: self.confirming.get().map(|id| id.to_string()),
            busy: request.busy(),
            notice: self.notice.get(),
            problem: session::problem(&request, session::RETRY_SAFE)
                .or_else(|| load.error().map(str::to_owned)),
        })
    }

    /// Stops following a pairing, telling the server when one was shown.
    fn stop_pairing(&self) {
        self.pairing_run.set(self.pairing_run.get() + 1);
        if let Form::Pairing {
            connection,
            pairing,
            ..
        } = self.form.get_untracked()
        {
            let unfinished = pairing.as_ref().is_none_or(|p| !p.finished());
            if unfinished && let Ok(server) = session::current() {
                let client = server.client.clone();
                session::spawn_held(async move {
                    let _ = client.stop_social_pairing(connection).await;
                });
            }
        }
    }

    /// Follows the pairing of `connection` while the form shows it.
    fn follow(&self, connection: Uuid) {
        let Ok(server) = session::current() else {
            return;
        };
        let client = server.client.clone();
        let run = self.pairing_run.get();
        let runs = self.pairing_run.clone();
        let form = self.form;
        let list = self.list.clone();
        let owner = self.owner;
        let current = move || runs.get() == run;
        let still = current.clone();
        self.owner.run(|| {
            spawn(async move {
                social::follow_pairing(
                    client.clone(),
                    PairingTarget::Connection(connection),
                    move |pairing| {
                        if !current() {
                            return false;
                        }
                        let paired = matches!(pairing, Pairing::Paired { .. });
                        session::try_update(form, |form| {
                            if let Form::Pairing { pairing: now, .. } = form {
                                *now = Some(pairing);
                            }
                        });
                        if paired {
                            list.reload(owner, client.clone().social_connections());
                        }
                        true
                    },
                    move |error| {
                        if !still() {
                            return false;
                        }
                        session::try_update(form, |form| {
                            if let Form::Pairing { error: now, .. } = form {
                                *now = error.map(session::redact_keys);
                            }
                        })
                    },
                )
                .await;
            });
        });
    }
}

fn providers() -> Vec<SocialProvider> {
    [
        (Provider::Telegram, "Send messages and watch Telegram chats."),
        (Provider::Discord, "Send messages and follow Discord channels."),
        (
            Provider::WhatsApp,
            "Ask a bot to connect WhatsApp. It shows a QR code in chat to link your personal account.",
        ),
    ]
    .into_iter()
    .map(|(provider, description)| SocialProvider {
        id: provider.as_str().to_owned(),
        label: provider.label().to_owned(),
        description: description.to_owned(),
        action: (!provider.pairs()).then(|| format!("Add {}", provider.label())),
    })
    .collect()
}

fn row(connection: &Connection) -> SocialRow {
    let paused = connection.state != ConnectionState::Active;
    let platform = connection.provider.label();
    let mut warnings = Vec::new();
    if connection.receiver_conflict() {
        warnings.push("Another webhook, app, or server is receiving this bot's messages. Telegram delivers them to only one receiver. Remove the bot's webhook or stop the other app, then refresh.".to_owned());
    }
    if connection.health == Health::SignedOut {
        warnings.push("WhatsApp signed this device out. Pair again to keep using it.".to_owned());
    }
    if connection.health == Health::Refused {
        warnings.push(format!(
            "{platform} refused this bot's token or permissions, so it stopped listening. Check the bot in {platform}'s developer settings, then replace the token."
        ));
    }
    SocialRow {
        id: connection.id.to_string(),
        provider: connection.provider.as_str().to_owned(),
        title: format!("{platform} · {}", connection.display_name),
        detail: format!(
            "{}{} · {}",
            connection
                .username
                .as_ref()
                .map(|u| format!("@{u} · "))
                .unwrap_or_default(),
            connection.state.as_str(),
            connection.health_label()
        ),
        paused,
        pause_label: if paused { "Resume" } else { "Pause" }.into(),
        replace_label: if connection.provider.pairs() {
            "Pair again"
        } else {
            "Replace token"
        }
        .into(),
        warnings,
    }
}

fn shown_form(form: &Form, connections: &[Connection]) -> Option<SocialForm> {
    match form {
        Form::Closed => None,
        Form::Token {
            provider,
            replacing,
            ..
        } => Some(SocialForm {
            title: format!(
                "{} · {}",
                provider.label(),
                if replacing.is_some() {
                    "Replace token"
                } else {
                    "Connect"
                }
            ),
            help: format!(
                "{} The API stores the token encrypted and uses it to call the platform. The assistant never sees the token, and it stays out of chat history.",
                provider.token_help()
            ),
            token_label: format!("{} bot token", provider.label()),
            portal_label: provider.portal().map(|(label, _)| label.to_owned()),
            portal_url: provider.portal().map(|(_, url)| url.to_owned()),
            submit_label: if replacing.is_some() {
                "Replace token"
            } else {
                "Connect"
            }
            .into(),
            pairing: None,
        }),
        Form::Pairing {
            connection,
            name,
            pairing,
            error,
        } => {
            let linked = connections.iter().find(|c| c.id == *connection);
            let (state, code, message) = match pairing {
                None | Some(Pairing::Starting) => ("starting", None, "Preparing a code…".to_owned()),
                Some(Pairing::Code { code, .. }) => (
                    "code",
                    Some(code.clone()),
                    "On your phone, open WhatsApp → Settings → Linked devices → Link a device, and scan this code. It refreshes on its own.".to_owned(),
                ),
                Some(Pairing::Paired { connection }) => (
                    "paired",
                    None,
                    format!(
                        "Linked as {}{}.",
                        connection.display_name,
                        connection
                            .username
                            .as_ref()
                            .map(|number| format!(" ({number})"))
                            .unwrap_or_default()
                    ),
                ),
                Some(Pairing::Expired) => ("expired", None, "No code was scanned in time.".to_owned()),
                Some(Pairing::Failed { message }) => {
                    ("failed", None, session::redact_keys(message.clone()))
                }
                Some(_) => ("failed", None, "Pairing stopped.".to_owned()),
            };
            Some(SocialForm {
                title: format!(
                    "Your personal WhatsApp · {}",
                    linked.map_or(name.as_str(), |c| c.display_name.as_str())
                ),
                help: format!(
                    "{} The API keeps the device keys encrypted. The assistant never sees them.",
                    Provider::WhatsApp.token_help()
                ),
                pairing: Some(SocialPairing {
                    state: state.into(),
                    code,
                    message: match error {
                        Some(error) => format!("{message} {error}"),
                        None => message,
                    },
                    title: "Pair again".into(),
                }),
                ..SocialForm::default()
            })
        }
    }
}

fn provider_of(id: &str) -> Result<Provider, String> {
    match Provider::from(id.to_owned()) {
        provider @ (Provider::Telegram | Provider::Discord) => Ok(provider),
        _ => Err(format!("{id} is not added with a token.")),
    }
}

/// The request ID of a connect from form `form` with `token`: the same
/// token from the same form is the same request.
fn connect_id(form: Uuid, token: &str) -> Uuid {
    Uuid::new_v5(&form, token.as_bytes())
}

/// Settings → Socials.
#[module]
pub struct SettingsSocials;

#[module]
impl SettingsSocials {
    /// Opens the pane: it loads the connections, and reads them again while it shows.
    pub fn open(_cx: &mut ModuleCx) -> Lease {
        forms::open(Pane::new)
    }

    /// The pane, live.
    pub fn state(pane: Lease, _cx: &mut ModuleCx) -> Result<Memo<SocialsState>, String> {
        forms::state(pane, Pane::state)
    }

    /// Reads the list again, and clears the last action's lines.
    pub fn refresh(pane: Lease, _cx: &mut ModuleCx) -> Result<(), String> {
        let pane = forms::get::<Pane>(pane)?;
        if !pane.request.with_untracked(Request::busy) {
            pane.request.set(Request::Idle);
            pane.notice.set(None);
        }
        pane.reload();
        Ok(())
    }

    /// Opens the token form for a new `provider` bot (`"telegram"`,
    /// `"discord"`).
    pub fn add(pane: Lease, provider: String, _cx: &mut ModuleCx) -> Result<(), String> {
        let pane = forms::get::<Pane>(pane)?;
        let provider = provider_of(&provider)?;
        pane.stop_pairing();
        pane.form.set(Form::Token {
            provider,
            replacing: None,
            id: Uuid::new_v4(),
        });
        pane.notice.set(None);
        Ok(())
    }

    /// Replaces connection `id`'s token, or pairs WhatsApp again.
    pub fn replace(pane: Lease, id: String, _cx: &mut ModuleCx) -> Result<(), String> {
        let pane = forms::get::<Pane>(pane)?;
        let id = Uuid::parse_str(&id).map_err(|_| "This connection is unknown.".to_owned())?;
        let connection = pane
            .list
            .load
            .with_untracked(|load| {
                load.items()
                    .and_then(|all| all.iter().find(|c| c.id == id).cloned())
            })
            .ok_or("This connection is no longer available.")?;
        pane.stop_pairing();
        pane.notice.set(None);
        if connection.provider.pairs() {
            pane.form.set(Form::Pairing {
                connection: id,
                name: connection.display_name,
                pairing: None,
                error: None,
            });
            pane.follow(id);
        } else {
            pane.form.set(Form::Token {
                provider: connection.provider,
                replacing: Some(id),
                id: Uuid::new_v4(),
            });
        }
        Ok(())
    }

    /// Shows a new code once the last one expired or failed.
    pub fn new_code(pane: Lease, _cx: &mut ModuleCx) -> Result<(), String> {
        let pane = forms::get::<Pane>(pane)?;
        let Form::Pairing { connection, .. } = pane.form.get_untracked() else {
            return Ok(());
        };
        pane.pairing_run.set(pane.pairing_run.get() + 1);
        pane.form.update(|form| {
            if let Form::Pairing { pairing, error, .. } = form {
                *pairing = None;
                *error = None;
            }
        });
        pane.follow(connection);
        Ok(())
    }

    /// Closes the form; a pairing under way stops.
    pub fn cancel(pane: Lease, _cx: &mut ModuleCx) -> Result<(), String> {
        let pane = forms::get::<Pane>(pane)?;
        pane.stop_pairing();
        pane.form.set(Form::Closed);
        if !pane.request.with_untracked(Request::busy) {
            pane.request.set(Request::Idle);
        }
        Ok(())
    }

    /// Sends the token form's `token`.
    pub fn submit(pane: Lease, token: String, _cx: &mut ModuleCx) -> Result<(), String> {
        let pane = forms::get::<Pane>(pane)?;
        let Form::Token {
            provider,
            replacing,
            id,
        } = pane.form.get_untracked()
        else {
            return Ok(());
        };
        let token = token.trim().to_owned();
        if token.is_empty() {
            session::try_update(pane.request, |r| r.reject("Paste the bot token first."));
            return Ok(());
        }
        let op = match replacing {
            Some(id) => Op::Replace {
                id,
                token: Token(token),
            },
            None => Op::Connect {
                provider,
                request_id: connect_id(id, &token),
                token: Token(token),
            },
        };
        let client = session::current()?.client.clone();
        let (form, notice, list, request) =
            (pane.form, pane.notice, pane.list.clone(), pane.request);
        session::submit(
            request,
            op,
            move |op| async move {
                match op {
                    Op::Connect {
                        provider,
                        token: Token(token),
                        request_id,
                    } => client.connect_social(provider, token, request_id).await,
                    Op::Replace {
                        id,
                        token: Token(token),
                    } => {
                        client.clone().replace_social_token(id, token).await?;
                        client.social_connection(id).await
                    }
                    _ => unreachable!("a token op"),
                }
            },
            move |connection: Connection| {
                let replaced = replacing.is_some();
                list.edit(|all| {
                    all.retain(|c| c.id != connection.id);
                    all.push(connection);
                });
                form.try_set(Form::Closed);
                notice.try_set(Some(
                    if replaced {
                        "Token replaced."
                    } else {
                        "Connected. Any bot can use this connection when you ask."
                    }
                    .into(),
                ));
                // The token goes with the request.
                request.try_set(Request::Idle);
            },
        );
        Ok(())
    }

    /// Pauses connection `id`, or resumes it when paused.
    pub fn toggle_active(pane: Lease, id: String, _cx: &mut ModuleCx) -> Result<(), String> {
        let pane = forms::get::<Pane>(pane)?;
        let id = Uuid::parse_str(&id).map_err(|_| "This connection is unknown.".to_owned())?;
        let Some(paused) = pane.list.load.with_untracked(|load| {
            load.items()
                .and_then(|all| all.iter().find(|c| c.id == id))
                .map(|c| c.state != ConnectionState::Active)
        }) else {
            return Ok(());
        };
        let client = session::current()?.client.clone();
        let (list, request) = (pane.list.clone(), pane.request);
        session::submit(
            request,
            Op::Active { id, active: paused },
            move |op| {
                let Op::Active { id, active } = op else {
                    unreachable!("an active op")
                };
                client.set_social_active(id, active)
            },
            move |connection: Connection| {
                list.edit(|all| {
                    if let Some(now) = all.iter_mut().find(|c| c.id == connection.id) {
                        *now = connection;
                    }
                });
                request.try_set(Request::Idle);
            },
        );
        Ok(())
    }

    /// Asks to confirm disconnecting `id`, or stops asking with none.
    pub fn confirm_disconnect(
        pane: Lease,
        id: Option<String>,
        _cx: &mut ModuleCx,
    ) -> Result<(), String> {
        let pane = forms::get::<Pane>(pane)?;
        pane.confirming
            .set(id.and_then(|id| Uuid::parse_str(&id).ok()));
        Ok(())
    }

    /// Disconnects connection `id` for every bot. A disconnect whose answer
    /// is lost counts as done once the list no longer has it.
    pub fn disconnect(pane: Lease, id: String, _cx: &mut ModuleCx) -> Result<(), String> {
        let pane = forms::get::<Pane>(pane)?;
        let id = Uuid::parse_str(&id).map_err(|_| "This connection is unknown.".to_owned())?;
        let client = session::current()?.client.clone();
        let (list, request, notice, confirming, form) = (
            pane.list.clone(),
            pane.request,
            pane.notice,
            pane.confirming,
            pane.form,
        );
        session::submit(
            request,
            Op::Disconnect(id),
            move |op| {
                let Op::Disconnect(id) = op else {
                    unreachable!("a disconnect")
                };
                let listed = client.clone();
                remove_reconciled(client.disconnect_social(id), async move {
                    listed
                        .social_connections()
                        .await
                        .map(|all| all.iter().any(|c| c.id == id))
                })
            },
            move |()| {
                list.edit(|all| all.retain(|c| c.id != id));
                confirming.try_set(None);
                session::try_update(form, |now| {
                    let replacing = match now {
                        Form::Token { replacing, .. } => *replacing == Some(id),
                        Form::Pairing { connection, .. } => *connection == id,
                        Form::Closed => false,
                    };
                    if replacing {
                        *now = Form::Closed;
                    }
                });
                notice.try_set(Some(
                    "Disconnected. Bots can no longer use this connection.".into(),
                ));
                request.try_set(Request::Idle);
            },
        );
        Ok(())
    }

    /// Closes the pane; a pairing under way stops.
    pub fn close(pane: Lease, _cx: &mut ModuleCx) {
        if let Ok(form) = forms::get::<Pane>(pane) {
            form.stop_pairing();
        }
        forms::close(pane);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn connection(provider: Provider, health: Health, state: ConnectionState) -> Connection {
        Connection {
            id: Uuid::nil(),
            provider,
            remote_id: "1".into(),
            display_name: "Ops".into(),
            username: Some("ops_bot".into()),
            state,
            health,
            generation: 1,
            instructions: String::new(),
            message_content: false,
        }
    }

    #[test]
    fn a_row_names_the_account_and_what_is_wrong_with_it() {
        let ok = row(&connection(
            Provider::Telegram,
            Health::Connected,
            ConnectionState::Active,
        ));
        assert_eq!(ok.title, "Telegram · Ops");
        assert_eq!(ok.detail, "@ops_bot · active · connected");
        assert_eq!(ok.pause_label, "Pause");
        assert_eq!(ok.replace_label, "Replace token");
        assert!(ok.warnings.is_empty());
        let refused = row(&connection(
            Provider::Discord,
            Health::Refused,
            ConnectionState::Paused,
        ));
        assert_eq!(refused.pause_label, "Resume");
        assert_eq!(refused.detail, "@ops_bot · paused · token refused");
        assert_eq!(
            refused.warnings,
            [
                "Discord refused this bot's token or permissions, so it stopped listening. Check the bot in Discord's developer settings, then replace the token."
            ]
        );
        let signed_out = row(&connection(
            Provider::WhatsApp,
            Health::SignedOut,
            ConnectionState::Active,
        ));
        assert_eq!(signed_out.replace_label, "Pair again");
        assert_eq!(
            signed_out.warnings,
            ["WhatsApp signed this device out. Pair again to keep using it."]
        );
    }

    #[test]
    fn whatsapp_is_connected_from_a_chat_not_with_a_token() {
        let shown = providers();
        assert_eq!(shown[0].action.as_deref(), Some("Add Telegram"));
        assert_eq!(shown[1].action.as_deref(), Some("Add Discord"));
        assert_eq!(shown[2].action, None);
        assert!(provider_of("whatsapp").is_err());
        assert_eq!(provider_of("discord"), Ok(Provider::Discord));
    }

    #[test]
    fn the_same_token_from_the_same_form_is_the_same_request() {
        let form = Uuid::from_u128(1);
        assert_eq!(connect_id(form, "123:abc"), connect_id(form, "123:abc"));
        assert_ne!(connect_id(form, "123:abc"), connect_id(form, "123:abd"));
        assert_ne!(
            connect_id(form, "123:abc"),
            connect_id(Uuid::from_u128(2), "123:abc")
        );
    }

    #[test]
    fn the_pairing_shows_its_code_then_who_it_linked() {
        let pairing = |pairing| Form::Pairing {
            connection: Uuid::nil(),
            name: "Me".into(),
            pairing,
            error: None,
        };
        let code = shown_form(
            &pairing(Some(Pairing::Code {
                code: "2@abc".into(),
                expires_in: 60,
            })),
            &[],
        )
        .unwrap()
        .pairing
        .unwrap();
        assert_eq!(code.state, "code");
        assert_eq!(code.code.as_deref(), Some("2@abc"));
        let linked = connection(
            Provider::WhatsApp,
            Health::Connected,
            ConnectionState::Active,
        );
        let paired = shown_form(
            &pairing(Some(Pairing::Paired {
                connection: Box::new(Connection {
                    username: Some("+33 6".into()),
                    ..linked
                }),
            })),
            &[],
        )
        .unwrap();
        assert_eq!(paired.title, "Your personal WhatsApp · Me");
        assert_eq!(paired.pairing.unwrap().message, "Linked as Ops (+33 6).");
    }

    #[test]
    fn a_token_form_names_its_provider_and_what_it_does() {
        let form = shown_form(
            &Form::Token {
                provider: Provider::Telegram,
                replacing: Some(Uuid::nil()),
                id: Uuid::nil(),
            },
            &[],
        )
        .unwrap();
        assert_eq!(form.title, "Telegram · Replace token");
        assert_eq!(form.token_label, "Telegram bot token");
        assert_eq!(form.portal_label.as_deref(), Some("Open BotFather"));
        assert_eq!(form.submit_label, "Replace token");
    }
}
