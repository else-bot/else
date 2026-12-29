//! A bot asking to connect an account: an MCP server's sign-in or an inbox.
//! The phone signs in as the desktop does (else_client::connect): the
//! provider's page opens in an iOS sign-in sheet, a loopback listener in
//! the app catches its redirect, and the API redeems it. The listener then
//! sends the sheet to the app's scheme, which closes it.

use std::time::Duration;

use else_client::api::ClientError;
use else_client::connect::{Consent, Flow, ReadyCopy, Resolution, SignIn};
use else_client::oauth::callback::Finish;
use futures_util::future::{Either, select};
use nsh_core::prelude::*;
use nsh_oauth2::{AuthSessionOutcome, AuthSessionRequest, close_auth_session, open_auth_session};
use uuid::Uuid;

use crate::session;

/// The scheme the loopback listener redirects to once the provider sent
/// the owner back; the sheet closes on it.
pub const SCHEME: &str = "elsebot-signin";

/// Where the card is, as the owner sees it.
#[derive(Debug, Clone, PartialEq)]
pub enum Phase {
    /// Reading whether the account is already connected.
    Checking,
    /// Waiting for the owner, with why the last attempt did not finish.
    Ready(Option<String>),
    /// The provider's page is open, at its address once it opened (what
    /// Reopen browser opens again).
    SigningIn(Option<String>),
    /// The provider sent the owner back; the API redeems the sign-in.
    Exchanging,
    Confirming,
    /// Connected, but approving the card failed: confirm again.
    ConfirmationRequired(String),
    CheckFailed(String),
    Cancelling,
    /// Settled; the question's update replaces the card.
    Done,
}

impl Phase {
    pub fn of(result: Result<Resolution, ClientError>, hint: Option<String>) -> Self {
        match result {
            Ok(Resolution::Disconnected) => Self::Ready(hint),
            Ok(Resolution::ConfirmationRequired(error)) => Self::ConfirmationRequired(error),
            Ok(Resolution::Recorded | Resolution::Cancelled) => Self::Done,
            Err(error) => Self::CheckFailed(error.to_string()),
        }
    }

    /// What the card says while it works, in place of its buttons.
    pub fn working(&self) -> Option<&'static str> {
        match self {
            Self::Checking => Some("Checking the connection…"),
            Self::SigningIn(_) => Some("Waiting for the sign-in…"),
            Self::Exchanging => Some("Finishing the sign-in…"),
            Self::Confirming => Some("Connecting…"),
            Self::Cancelling => Some("Declining…"),
            Self::Done => Some("Done"),
            Self::Ready(_) | Self::ConfirmationRequired(_) | Self::CheckFailed(_) => None,
        }
    }

    /// The main button: what it says and what it does. None while the card
    /// works.
    pub fn action(&self, copy: &ReadyCopy, takes_password: bool) -> Option<(&'static str, Action)> {
        if self.working().is_some() {
            return None;
        }
        Some(match self {
            Self::ConfirmationRequired(_) => ("Confirm", Action::Confirm),
            Self::CheckFailed(_) => ("Check again", Action::Check),
            Self::Ready(Some(_)) if !takes_password => (copy.retry, Action::SignIn),
            Self::Ready(_) if takes_password => (copy.action, Action::SavePassword),
            _ => (copy.action, Action::SignIn),
        })
    }

    /// Decline shows beside the main button.
    pub fn can_decline(&self) -> bool {
        matches!(self, Self::Ready(_) | Self::CheckFailed(_))
    }

    /// The line under the buttons, and whether it says what failed.
    pub fn note(&self, copy: &ReadyCopy) -> Option<(String, bool)> {
        match self {
            Self::Ready(Some(hint)) => Some((hint.clone(), true)),
            Self::ConfirmationRequired(error) | Self::CheckFailed(error) => {
                Some((error.clone(), true))
            }
            Self::Ready(None) => Some((copy.hint.to_owned(), false)),
            _ => None,
        }
    }
}

/// What the card's main button does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Confirm,
    Check,
    SignIn,
    SavePassword,
}

/// The flow for `question` of `bot`, finishing in the app's scheme.
pub fn flow(
    client: std::sync::Arc<crate::api::Client>,
    bot: Uuid,
    question: Uuid,
    consent: Consent,
) -> Flow {
    Flow {
        client,
        bot,
        question,
        consent,
        finish: Finish::Redirect(format!("{SCHEME}://done")),
    }
}

/// What the card offers: the page opens in a sheet over the app, not in a
/// browser.
pub fn copy(flow: &Flow) -> ReadyCopy {
    let mut copy = flow.ready_copy();
    if copy.opens_browser {
        if copy.action == "Connect in browser" {
            copy.action = "Sign in";
        }
        copy.hint = "Opens the provider's sign-in page";
    }
    copy
}

/// The account line: an MCP card's context already names the provider and
/// its scopes; an inbox card names the address.
pub fn account(consent: &Consent) -> Option<String> {
    match consent {
        Consent::Mcp(_) => None,
        Consent::Email(email) => Some(format!(
            "{} · {}{}",
            email.address,
            email.provider.label(),
            if email.replaces.is_some() {
                ". Replaces its current sign-in."
            } else {
                ""
            }
        )),
    }
}

/// Signs in, then confirms; or reads back where the connection is with why
/// it did not finish. `opened` hears the provider's page address once it
/// opened, `exchanging` when the provider sent the owner back, `confirming`
/// when the sign-in was redeemed and approval starts.
pub async fn sign_in(
    flow: &Flow,
    opened: impl Fn(&str),
    exchanging: impl Fn(),
    confirming: impl Fn(),
) -> Phase {
    let hint = match signed_in(flow, opened, exchanging).await {
        Ok(()) => {
            confirming();
            return confirm(flow).await;
        }
        Err(error) => error,
    };
    Phase::of(flow.recover().await, Some(hint))
}

/// Saves an inbox's app-specific password, then confirms; `confirming`
/// hears when it was saved.
pub async fn save_password(flow: &Flow, password: String, confirming: impl Fn()) -> Phase {
    let (result, hint) = match flow.save_password(password).await {
        Ok(()) => {
            confirming();
            (flow.confirm().await, None)
        }
        Err(error) => (flow.recover().await, Some(error.to_string())),
    };
    Phase::of(result, hint)
}

/// Approves the card with the connected account.
pub async fn confirm(flow: &Flow) -> Phase {
    Phase::of(flow.confirm().await, None)
}

/// Opens the provider's page in a sign-in sheet and waits for the
/// provider to send the owner back. Until then, closing the sheet or the
/// question settling elsewhere abandons the sign-in; once the callback is
/// in, it is redeemed whatever the sheet does, so an exchange the server
/// started is never dropped. The error is the hint the card shows next.
pub async fn signed_in(
    flow: &Flow,
    opened: impl Fn(&str),
    exchanging: impl Fn(),
) -> Result<(), String> {
    // The card's own view may be scrolled away; the question decides.
    let withdrawn = || session::question_pending(flow.bot, flow.question) == Some(false);
    let mut signin: SignIn = flow.sign_in().await.map_err(|e| e.to_string())?;
    if withdrawn() {
        return Err("The connection request was withdrawn.".into());
    }
    let sheet = open_auth_session(AuthSessionRequest::new(signin.url(), SCHEME));
    opened(signin.url());
    let settled = async {
        while !withdrawn() {
            timer(Duration::from_secs(1)).await;
        }
    };
    let received = {
        let received = signin.received();
        futures_util::pin_mut!(received, sheet, settled);
        // The sheet is polled first so it has started before anything can
        // close it, and polled again after a close: only then does iOS
        // dismiss it.
        match select(select(sheet.as_mut(), settled), received).await {
            Either::Left((Either::Left((outcome, _)), received)) => match outcome {
                // The listener redirected to the app: its callback is in,
                // or about to be.
                Ok(AuthSessionOutcome::Completed(_)) => received.await,
                // Closed by the owner, or replaced by another sheet.
                Ok(_) => return Err("Sign-in was closed before it finished.".into()),
                Err(error) => return Err(format!("The sign-in page could not open: {error}")),
            },
            Either::Left((Either::Right(((), _)), _)) => {
                close_auth_session();
                let _ = sheet.await;
                return Err("The connection request was withdrawn.".into());
            }
            Either::Right((received, _)) => {
                close_auth_session();
                let _ = sheet.await;
                received
            }
        }
    }
    .map_err(|e| e.to_string())?;
    exchanging();
    signin.redeem(received).await.map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn browser() -> ReadyCopy {
        ReadyCopy {
            action: "Sign in",
            retry: "Sign in again",
            hint: "Opens the provider's sign-in page",
            opens_browser: true,
        }
    }

    #[test]
    fn a_disconnected_account_returns_to_ready_with_the_reason() {
        assert_eq!(
            Phase::of(Ok(Resolution::Disconnected), Some("Closed.".into())),
            Phase::Ready(Some("Closed.".into()))
        );
        assert_eq!(Phase::of(Ok(Resolution::Recorded), None), Phase::Done);
        assert_eq!(
            Phase::of(Err(ClientError::Protocol("offline".into())), None),
            Phase::CheckFailed("Unexpected response from the API: offline".into())
        );
    }

    #[test]
    fn the_main_button_follows_the_phase() {
        let copy = browser();
        assert_eq!(Phase::Checking.action(&copy, false), None);
        assert_eq!(
            Phase::Ready(None).action(&copy, false),
            Some(("Sign in", Action::SignIn))
        );
        assert_eq!(
            Phase::Ready(Some("Closed.".into())).action(&copy, false),
            Some(("Sign in again", Action::SignIn))
        );
        assert_eq!(
            Phase::Ready(Some("Paste it first.".into())).action(&copy, true),
            Some(("Sign in", Action::SavePassword))
        );
        assert_eq!(
            Phase::ConfirmationRequired("No.".into()).action(&copy, false),
            Some(("Confirm", Action::Confirm))
        );
        assert_eq!(
            Phase::CheckFailed("Offline.".into()).action(&copy, false),
            Some(("Check again", Action::Check))
        );
        assert!(Phase::CheckFailed("Offline.".into()).can_decline());
        assert!(!Phase::ConfirmationRequired("No.".into()).can_decline());
    }

    #[test]
    fn the_note_says_what_failed() {
        let copy = browser();
        assert_eq!(
            Phase::Ready(None).note(&copy),
            Some(("Opens the provider's sign-in page".into(), false))
        );
        assert_eq!(
            Phase::Ready(Some("Closed.".into())).note(&copy),
            Some(("Closed.".into(), true))
        );
        assert_eq!(Phase::Confirming.note(&copy), None);
    }
}
