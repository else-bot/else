mod client;
mod protocol;
mod store;

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use else_wire::mcp::{McpAuthorization, McpConnectionStatus, McpState};
use oauth2::TokenResponse;
use rmcp::transport::auth::{AuthError, AuthorizationMetadata};
use serde::Deserialize;
use uuid::Uuid;
use zeroize::Zeroizing;

use super::{Error, Transport, transport};
pub use client::RegisteredClient;
use protocol::{Discovery, Flow, auth_error, discover};
pub(super) use store::Store;
use store::{Credential, now};

const AUTH_LIFETIME: Duration = Duration::from_secs(600);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Complete {
    pub request_id: Uuid,
    pub state: String,
    pub code: Option<String>,
    pub error: Option<String>,
    pub iss: Option<String>,
}

struct Pending {
    id: Uuid,
    flow: Flow,
    expires: Instant,
    previous: Option<Box<Credential>>,
}

enum State {
    Disconnected,
    Required(Discovery),
    Authorizing(Box<Pending>),
    Authorized(Box<Credential>),
    ReauthRequired(Discovery),
}

pub(super) struct Session {
    store: Store,
    client: Option<Arc<RegisteredClient>>,
    state: State,
    connection: Option<Open>,
    /// Cancelled whenever the connection closes, which every sign-in,
    /// configuration or package change does, so requests made outside the
    /// connection, such as MCP event streams, end too.
    revoked: tokio_util::sync::CancellationToken,
}

/// A live connection and the filled config it was opened with, so a task
/// secret the owner replaced reconnects instead of reusing the old values.
struct Open {
    connection: transport::Connection,
    config: Transport,
}

impl Session {
    pub(super) async fn open(
        store: Store,
        client: Option<Arc<RegisteredClient>>,
    ) -> Result<Self, Error> {
        let state = store
            .load()
            .await?
            .map_or(State::Disconnected, |credential| {
                State::Authorized(Box::new(credential))
            });
        Ok(Self {
            store,
            client,
            state,
            connection: None,
            revoked: tokio_util::sync::CancellationToken::new(),
        })
    }

    pub(super) fn status(&mut self) -> McpConnectionStatus {
        if let State::Authorizing(pending) = &self.state
            && pending.expires <= Instant::now()
        {
            let id = pending.id;
            self.cancel(id);
        }
        let (status, metadata, scopes): (_, Option<&AuthorizationMetadata>, &[String]) =
            match &self.state {
                State::Disconnected => (
                    if self.connection.is_some() {
                        McpState::Connected
                    } else {
                        McpState::Disconnected
                    },
                    None,
                    &[],
                ),
                State::Required(discovery) => (
                    McpState::Disconnected,
                    Some(&discovery.metadata),
                    &discovery.scopes,
                ),
                State::Authorizing(pending) => (
                    McpState::Authorizing,
                    Some(&pending.flow.discovery.metadata),
                    &pending.flow.discovery.scopes,
                ),
                State::Authorized(credential) => {
                    let expired = credential.expires_at().is_some_and(|at| at <= now());
                    (
                        if expired && credential.token.refresh_token().is_none() {
                            McpState::ReauthRequired
                        } else {
                            McpState::Connected
                        },
                        Some(&credential.metadata),
                        &credential.scopes,
                    )
                }
                State::ReauthRequired(discovery) => (
                    McpState::ReauthRequired,
                    Some(&discovery.metadata),
                    &discovery.scopes,
                ),
            };
        McpConnectionStatus {
            status,
            provider: metadata.and_then(|metadata| metadata.issuer.clone()),
            scopes: scopes.to_vec(),
        }
    }

    pub(super) async fn request(
        &mut self,
        config: &Transport,
        method: String,
        params: serde_json::Value,
        guard: &super::Guard,
    ) -> Result<serde_json::Value, Error> {
        self.close_unless_opened_with(config).await;
        if !transport::METHODS.contains(&method.as_str()) || !params.is_object() {
            return Err(Error::Invalid(
                "Use a supported MCP method with object params.",
            ));
        }
        self.status();
        if matches!(
            self.state,
            State::Required(_) | State::Authorizing(_) | State::ReauthRequired(_)
        ) {
            return Err(Error::AuthRequired(Box::new(self.status())));
        }
        self.refresh(false).await?;
        let mut retried = false;
        loop {
            let result = match self.ensure_connection(config).await {
                Ok(()) => {
                    guard.live().await?;
                    self.connection
                        .as_mut()
                        .expect("connected MCP")
                        .connection
                        .request(method.clone(), params.clone())
                        .await
                }
                Err(error) => Err(error),
            };
            match result {
                Err(Error::AuthChallenge(challenge)) => {
                    self.close().await;
                    if !retried
                        && matches!(self.state, State::Authorized(_))
                        && method != "tools/call"
                    {
                        retried = true;
                        match self.refresh(true).await {
                            Ok(()) | Err(Error::AuthRequired(_)) => {}
                            Err(error) => return Err(error),
                        }
                        if matches!(self.state, State::Authorized(_)) {
                            continue;
                        }
                    }
                    let Transport::Http { url, .. } = config else {
                        return Err(Error::Connection);
                    };
                    let mut discovery = discover(url, &challenge).await?;
                    let was_authorized =
                        matches!(self.state, State::Authorized(_) | State::ReauthRequired(_));
                    let previous_scopes: &[String] = match &self.state {
                        State::Authorized(credential) => &credential.scopes,
                        State::ReauthRequired(discovery) => &discovery.scopes,
                        _ => &[],
                    };
                    for scope in previous_scopes {
                        if !discovery.scopes.contains(scope) {
                            discovery.scopes.push(scope.clone());
                        }
                    }
                    self.store.remove().await?;
                    self.state = if was_authorized {
                        State::ReauthRequired(discovery)
                    } else {
                        State::Required(discovery)
                    };
                    return Err(Error::AuthRequired(Box::new(self.status())));
                }
                Err(error @ (Error::Connection | Error::Http(_) | Error::Timeout)) => {
                    self.close().await;
                    return Err(error);
                }
                other => return other,
            }
        }
    }

    /// The access token of a GitHub sign-in made through the server's
    /// registered GitHub app, for authenticating git over HTTPS. A read first
    /// refreshes the token if needed, proves it still works, and turns a
    /// revoked one into `AuthRequired`.
    pub(super) async fn git_token(
        &mut self,
        config: &Transport,
    ) -> Result<Zeroizing<String>, Error> {
        self.request(
            config,
            "tools/list".into(),
            serde_json::json!({}),
            &super::Guard::unbound(),
        )
        .await?;
        self.github_token()
    }

    /// Any other provider's token is refused, so it can never reach github.com.
    fn github_token(&self) -> Result<Zeroizing<String>, Error> {
        let not_github = Error::Invalid("This MCP has no GitHub sign-in. Use the GitHub MCP's id.");
        let State::Authorized(credential) = &self.state else {
            return Err(not_github);
        };
        if self.issuer_of(credential).is_none() {
            return Err(not_github);
        }
        // GitHub reports the granted scopes as one comma-separated value.
        if !credential
            .scopes
            .iter()
            .flat_map(|scope| scope.split(','))
            .any(|scope| scope == "repo")
        {
            return Err(Error::Invalid(
                "This GitHub sign-in lacks the repo scope git needs. The owner must disconnect it and sign in again.",
            ));
        }
        Ok(Zeroizing::new(
            credential.token.access_token().secret().clone(),
        ))
    }

    /// Close a connection opened with other values as soon as the new ones
    /// are known, even if the operation then fails, so it cannot keep
    /// streaming with a replaced secret.
    async fn close_unless_opened_with(&mut self, config: &Transport) {
        if self
            .connection
            .as_ref()
            .is_some_and(|open| open.config != *config)
        {
            self.close().await;
        }
    }

    fn signed_in(&self, config: &Transport) -> Transport {
        let mut sent = config.clone();
        if let State::Authorized(credential) = &self.state
            && let Transport::Http { headers, .. } = &mut sent
        {
            headers.retain(|name, _| !name.eq_ignore_ascii_case("authorization"));
            headers.insert(
                "Authorization".into(),
                format!("Bearer {}", credential.token.access_token().secret()),
            );
        }
        sent
    }

    /// `config` signed in with a fresh token, for requests made outside the
    /// shared connection, such as MCP events. `rejected` refreshes the token
    /// even before it expires, after the server refused it.
    pub(super) async fn authorized(
        &mut self,
        config: &Transport,
        rejected: bool,
    ) -> Result<Transport, Error> {
        self.status();
        if matches!(
            self.state,
            State::Required(_) | State::Authorizing(_) | State::ReauthRequired(_)
        ) {
            return Err(Error::AuthRequired(Box::new(self.status())));
        }
        self.refresh(rejected).await?;
        Ok(self.signed_in(config))
    }

    pub(super) fn revoked(&self) -> tokio_util::sync::CancellationToken {
        self.revoked.clone()
    }

    async fn ensure_connection(&mut self, config: &Transport) -> Result<(), Error> {
        if self.connection.is_none() {
            let sent = self.signed_in(config);
            let connection = transport::connect(
                &sent,
                self.store.path(),
                self.store
                    .path()
                    .parent()
                    .and_then(Path::parent)
                    .expect("MCP data directory"),
            )
            .await?;
            self.connection = Some(Open {
                connection,
                config: config.clone(),
            });
        }
        Ok(())
    }

    pub(super) async fn authorize(
        &mut self,
        config: &Transport,
        redirect_uri: String,
    ) -> Result<McpAuthorization, Error> {
        self.close_unless_opened_with(config).await;
        self.store.require_key()?;
        let redirect = reqwest::Url::parse(&redirect_uri).ok().filter(|url| {
            url.scheme() == "http"
                && matches!(url.host_str(), Some("127.0.0.1" | "[::1]"))
                && url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none()
        });
        if redirect.is_none() {
            return Err(Error::Invalid(
                "MCP sign-in needs a local loopback callback URL.",
            ));
        }
        self.status();
        let discovery = match &self.state {
            State::Authorizing(_) => {
                return Err(Error::Invalid("This MCP sign-in is already in progress."));
            }
            State::Required(discovery) | State::ReauthRequired(discovery) => discovery.clone(),
            State::Authorized(credential) => Discovery::from(&**credential),
            State::Disconnected => {
                let Transport::Http { url, .. } = config else {
                    return Err(Error::Invalid("This MCP does not use HTTP OAuth."));
                };
                let path = self.store.path();
                let data_dir = path
                    .parent()
                    .and_then(Path::parent)
                    .expect("MCP data directory");
                match transport::connect(config, path, data_dir).await {
                    Err(Error::AuthChallenge(challenge)) => discover(url, &challenge).await?,
                    Ok(mut connection) => {
                        connection.shutdown().await;
                        return Err(Error::Invalid(
                            "This MCP is already accessible without OAuth sign-in.",
                        ));
                    }
                    Err(error) => return Err(error),
                }
            }
        };
        let registered = self.registered_client(&discovery.metadata)?;
        let flow = protocol::begin(discovery, registered, redirect_uri).await?;
        let started = McpAuthorization {
            request_id: Uuid::new_v4(),
            authorization_url: flow.authorization_url().to_owned(),
            expires_in: AUTH_LIFETIME.as_secs(),
            provider: flow.discovery.metadata.issuer.clone(),
            scopes: flow.discovery.scopes.clone(),
        };
        self.close().await;
        let previous = match std::mem::replace(&mut self.state, State::Disconnected) {
            State::Authorized(credential) => Some(credential),
            _ => None,
        };
        self.state = State::Authorizing(Box::new(Pending {
            id: started.request_id,
            flow,
            expires: Instant::now() + AUTH_LIFETIME,
            previous,
        }));
        Ok(started)
    }

    pub(super) async fn complete(&mut self, callback: Complete) -> Result<(), Error> {
        self.store.require_key()?;
        let State::Authorizing(pending) = &self.state else {
            return Err(Error::Invalid(
                "This MCP sign-in has expired or was already completed.",
            ));
        };
        if callback.request_id != pending.id || !pending.flow.expects(&callback.state).await {
            return Err(Error::Invalid("The MCP sign-in callback state is invalid."));
        }
        if pending.expires <= Instant::now() {
            let id = pending.id;
            self.cancel(id);
            return Err(Error::Invalid("This MCP sign-in has expired."));
        }
        if !issuer_matches(&pending.flow.discovery.metadata, callback.iss.as_deref()) {
            return Err(Error::Invalid(
                "The MCP sign-in callback issuer is invalid.",
            ));
        }
        let credential = match (callback.error, callback.code) {
            (Some(_), _) => Err(Error::Invalid("MCP sign-in was denied or cancelled.")),
            (None, None) => Err(Error::Invalid(
                "The MCP sign-in callback did not include a valid code.",
            )),
            (None, Some(code)) => {
                pending
                    .flow
                    .finish(&code, &callback.state, callback.iss.as_deref())
                    .await
            }
        };
        self.end_authorizing();
        let credential = credential?;
        self.store.save(&credential).await?;
        self.state = State::Authorized(Box::new(credential));
        Ok(())
    }

    async fn refresh(&mut self, force: bool) -> Result<(), Error> {
        let State::Authorized(credential) = &self.state else {
            return Ok(());
        };
        if !force
            && credential
                .expires_at()
                .is_none_or(|expires| expires > now() + 30)
        {
            return Ok(());
        }
        match protocol::refresh(credential, self.issuer_of(credential)).await {
            Ok(refreshed) => {
                self.store.save(&refreshed).await?;
                self.state = State::Authorized(Box::new(refreshed));
                self.close().await;
                Ok(())
            }
            Err(AuthError::AuthorizationRequired | AuthError::TokenRefreshRejected(_)) => {
                let discovery = Discovery::from(&**credential);
                self.close().await;
                self.store.remove().await?;
                self.state = State::ReauthRequired(discovery);
                Err(Error::AuthRequired(Box::new(self.status())))
            }
            Err(error) => Err(auth_error(error)),
        }
    }

    /// The registered app that issued `credential`, if any.
    fn issuer_of(&self, credential: &Credential) -> Option<&RegisteredClient> {
        self.client
            .as_deref()
            .filter(|client| client.issued(credential))
    }

    fn registered_client(
        &self,
        metadata: &AuthorizationMetadata,
    ) -> Result<Option<&RegisteredClient>, Error> {
        if let Some(client) = self
            .client
            .as_deref()
            .filter(|client| client.applies(metadata))
        {
            return Ok(Some(client));
        }
        if metadata.issuer.as_deref() == Some("https://github.com/login/oauth") {
            return Err(Error::Invalid(
                "GitHub sign-in needs an OAuth app. Set ELSE_GITHUB_CLIENT_ID and ELSE_GITHUB_CLIENT_SECRET on the API server, then restart it and try again.",
            ));
        }
        Ok(None)
    }

    pub(super) async fn disconnect(&mut self) -> Result<(), Error> {
        self.close().await;
        self.store.remove().await?;
        self.state = State::Disconnected;
        Ok(())
    }

    pub(super) fn cancel(&mut self, request_id: Uuid) {
        if matches!(&self.state, State::Authorizing(pending) if pending.id == request_id) {
            self.end_authorizing();
        }
    }

    /// Leave a sign-in, restoring the account it would have replaced.
    fn end_authorizing(&mut self) {
        if let State::Authorizing(pending) = std::mem::replace(&mut self.state, State::Disconnected)
        {
            self.state = match pending.previous {
                Some(credential) => State::Authorized(credential),
                None => State::Required(pending.flow.discovery),
            };
        }
    }

    pub(super) fn cancel_pending(&mut self) -> McpConnectionStatus {
        if let State::Authorizing(pending) = &self.state {
            let id = pending.id;
            self.cancel(id);
        }
        self.status()
    }

    pub(super) async fn close(&mut self) {
        std::mem::take(&mut self.revoked).cancel();
        if let Some(mut open) = self.connection.take() {
            open.connection.shutdown().await;
        }
    }
}

/// RFC 9207: a callback must name the provider the sign-in started with,
/// and must name one when the provider says it always does.
fn issuer_matches(metadata: &AuthorizationMetadata, received: Option<&str>) -> bool {
    let required = metadata
        .additional_fields
        .get("authorization_response_iss_parameter_supported")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    match (metadata.issuer.as_deref(), received) {
        (Some(expected), Some(received)) => expected == received,
        (None, Some(_)) => false,
        (_, None) => !required,
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod fixtures;
