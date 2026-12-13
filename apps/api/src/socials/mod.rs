pub mod delivery;
pub mod pairing;
pub mod providers;
pub mod store;
pub mod types;

use crate::connector_core::actions::Start;
use crate::connector_core::workers::{Inbox, Refused, Worker, Workers};
use crate::{actor::Actor, credentials::SecretKey};
use serde_json::{Value, json};
use sqlx::SqlitePool;
use std::{collections::HashMap, sync::Arc, time::Duration};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;
use types::*;
use uuid::Uuid;

enum Operation {
    Command(Command),
    Send(SendMessage),
}
impl Operation {
    fn destination(&self) -> Option<&str> {
        match self {
            Self::Command(c) => c.destination(),
            Self::Send(message) => Some(&message.destination),
        }
    }
    fn mutates(&self) -> bool {
        match self {
            Self::Command(c) => c.mutates(),
            Self::Send(_) => true,
        }
    }
    fn sends(&self) -> bool {
        match self {
            Self::Command(c) => c.sends(),
            Self::Send(_) => true,
        }
    }
    fn payload(&self) -> Value {
        match self {
            Self::Command(c) => serde_json::to_value(c).expect("command serializes"),
            Self::Send(SendMessage {
                destination,
                body,
                reply_to,
                files,
            }) => {
                let mut payload = json!({"send":destination,"body":body,"reply_to":reply_to});
                if !files.is_empty() {
                    payload["files"] = files
                        .iter()
                        .map(|f| json!({"name":f.name,"media_type":f.media_type,"sha256":f.sha256}))
                        .collect();
                }
                payload
            }
        }
    }
}
struct Request {
    cancel: CancellationToken,
    generation: i64,
    bot: Uuid,
    turn: Uuid,
    action: Option<Uuid>,
    operation: Operation,
}
type Reply = oneshot::Sender<Result<Value, Error>>;
enum WorkerRequest {
    Action(Request, Reply),
    Discover {
        generation: i64,
        reply: oneshot::Sender<Result<Vec<Destination>, Error>>,
    },
    Resolve {
        generation: i64,
        username: String,
        reply: oneshot::Sender<Result<Destination, Error>>,
    },
}
impl WorkerRequest {
    fn reject(self) {
        match self {
            Self::Action(_, reply) => {
                let _ = reply.send(Err(Error::Inactive));
            }
            Self::Discover { reply, .. } => {
                let _ = reply.send(Err(Error::Inactive));
            }
            Self::Resolve { reply, .. } => {
                let _ = reply.send(Err(Error::Inactive));
            }
        }
    }
}
/// How long a listener must stay up before its connection counts as connected.
const LISTEN_SETTLE: Duration = Duration::from_secs(3);
/// How long a cancelled listener may take to shut its client down.
const LISTEN_SHUTDOWN: Duration = Duration::from_secs(10);

/// How long an inbox waits before listening again after its `failures`th
/// stop in a row: doubling from 10 s up to 15 minutes.
fn retry_delay(failures: u32) -> Duration {
    const FIRST: Duration = Duration::from_secs(10);
    const LONGEST: Duration = Duration::from_secs(15 * 60);
    FIRST
        .saturating_mul(1 << failures.saturating_sub(1).min(16))
        .min(LONGEST)
}

/// The failure count after a listen that stopped after `uptime`. Only a
/// listen that outlasted the wait it followed counts as recovered, so one
/// that hangs until a timeout on every try still backs off.
fn next_failures(failures: u32, uptime: Duration) -> u32 {
    if uptime > retry_delay(failures) {
        1
    } else {
        failures + 1
    }
}

pub struct Manager {
    pub db: SqlitePool,
    pub key: Arc<SecretKey>,
    transport: Arc<dyn providers::Transport>,
    scheduler: Arc<crate::scheduler::Scheduler>,
    workers: Workers<WorkerRequest>,
    pairings: Actor<HashMap<pairing::Purpose, pairing::Live>>,
}
impl Manager {
    pub fn new(
        db: SqlitePool,
        key: Arc<SecretKey>,
        scheduler: Arc<crate::scheduler::Scheduler>,
        transport: Arc<dyn providers::Transport>,
    ) -> Self {
        Self {
            db,
            key,
            transport,
            scheduler,
            workers: Workers::default(),
            pairings: Actor::default(),
        }
    }
    async fn worker(self: &Arc<Self>, id: Uuid) -> Result<Worker<WorkerRequest>, Error> {
        let manager = self.clone();
        self.workers
            .get_or_spawn(id, move |inbox| manager.worker_loop(id, inbox))
            .await
            .map(|(worker, _)| worker)
            .map_err(|refused| match refused {
                Refused::Full => Error::Busy,
                Refused::ShutDown => Error::Inactive,
            })
    }
    /// Start the connection's worker unless it runs, without reloading a
    /// running one.
    pub async fn ensure(self: &Arc<Self>, id: Uuid) {
        let _ = self.worker(id).await;
    }
    pub async fn changed(self: &Arc<Self>, id: Uuid) {
        if let Ok(w) = self.worker(id).await {
            w.changed();
        }
    }
    pub async fn validate(&self, p: Provider, t: &Token) -> Result<Identity, Error> {
        tokio::time::timeout(Duration::from_secs(20), self.transport.identity(p, t))
            .await
            .map_err(|_| Error::Platform)?
    }
    pub async fn discover(self: &Arc<Self>, id: Uuid) -> Result<Vec<Destination>, Error> {
        let c = store::connection(&self.db, id).await?;
        let worker = self.worker(id).await?;
        let (reply, result) = oneshot::channel();
        worker
            .try_send(WorkerRequest::Discover {
                generation: c.generation,
                reply,
            })
            .map_err(|_| Error::Busy)?;
        tokio::time::timeout(Duration::from_secs(30), result)
            .await
            .map_err(|_| Error::Platform)?
            .map_err(|_| Error::Inactive)?
    }
    async fn discover_session(
        &self,
        c: &Connection,
        session: &providers::Session,
    ) -> Result<Vec<Destination>, Error> {
        let list = tokio::time::timeout(
            Duration::from_secs(20),
            self.transport.destinations(session),
        )
        .await
        .map_err(|_| Error::Platform)??;
        store::save_destinations(&self.db, c.id, &list).await?;
        store::destinations(&self.db, c.id).await
    }
    /// The chat ID `destination` names. Tools resolve a public `@username`
    /// or share link when the bot first names a chat, so the owner approves,
    /// and triggers and receipts record, the ID incoming messages carry even
    /// if the username later moves. A WhatsApp phone number becomes its chat
    /// ID. Only work for the owner may look a username up.
    pub async fn resolve(
        self: &Arc<Self>,
        id: Uuid,
        bot: Uuid,
        turn: Uuid,
        destination: &str,
    ) -> Result<String, Error> {
        let c = store::connection(&self.db, id).await?;
        self.resolve_on(&c, bot, turn, destination).await
    }
    /// [`Self::resolve`] for a draft, which only a connection usable now
    /// may send; a trigger may still name a chat on a paused one.
    pub async fn resolve_usable(
        self: &Arc<Self>,
        id: Uuid,
        bot: Uuid,
        turn: Uuid,
        destination: &str,
    ) -> Result<String, Error> {
        let c = store::connection(&self.db, id).await?;
        c.state.usable(c.health)?;
        self.resolve_on(&c, bot, turn, destination).await
    }
    async fn resolve_on(
        self: &Arc<Self>,
        c: &Connection,
        bot: Uuid,
        turn: Uuid,
        destination: &str,
    ) -> Result<String, Error> {
        let id = c.id;
        let username = match providers::Named::parse(c.provider, destination)? {
            providers::Named::Id(id) => return Ok(id),
            providers::Named::Username(username) => username,
        };
        let access = store::authorize(
            &mut *self.db.acquire().await?,
            c,
            bot,
            turn,
            None,
            false,
            false,
        )
        .await?;
        if access != Access::Owner {
            tracing::debug!(connection = %id, %turn, "social lookup refused: only work for the owner may look a username up");
            return Err(Error::Forbidden);
        }
        let cancel = self.scheduler.cancellation(turn).await.unwrap_or_default();
        let worker = self.worker(id).await?;
        let (reply, result) = oneshot::channel();
        worker
            .try_send(WorkerRequest::Resolve {
                generation: c.generation,
                username,
                reply,
            })
            .map_err(|_| Error::Busy)?;
        let found = tokio::select! {
            _ = cancel.cancelled() => return Err(Error::Inactive),
            r = tokio::time::timeout(Duration::from_secs(30), result) => r,
        };
        Ok(found
            .map_err(|_| Error::Platform)?
            .map_err(|_| Error::Inactive)??
            .id)
    }
    async fn resolve_session(
        &self,
        c: &Connection,
        session: &providers::Session,
        username: &str,
    ) -> Result<Destination, Error> {
        let found = tokio::time::timeout(
            Duration::from_secs(20),
            self.transport.resolve(c, session, username),
        )
        .await
        .map_err(|_| Error::Platform)??;
        store::save_destinations(&self.db, c.id, std::slice::from_ref(&found)).await?;
        Ok(found)
    }
    async fn request(
        self: &Arc<Self>,
        id: Uuid,
        bot: Uuid,
        turn: Uuid,
        action: Option<Uuid>,
        operation: Operation,
    ) -> Result<Value, Error> {
        let c = store::connection(&self.db, id).await?;
        if let Operation::Command(cmd) = &operation
            && !c.provider.supports(cmd.operation())
        {
            return Err(Error::Unsupported);
        }
        let mut conn = self.db.acquire().await?;
        store::authorize(
            &mut conn,
            &c,
            bot,
            turn,
            operation.destination(),
            operation.mutates(),
            operation.sends(),
        )
        .await?;
        drop(conn);
        let worker = self.worker(id).await?;
        let (tx, rx) = oneshot::channel();
        let cancel = self.scheduler.cancellation(turn).await.unwrap_or_default();
        worker
            .try_send(WorkerRequest::Action(
                Request {
                    cancel,
                    generation: c.generation,
                    bot,
                    turn,
                    action,
                    operation,
                },
                tx,
            ))
            .map_err(|_| Error::Busy)?;
        tokio::time::timeout(Duration::from_secs(60), rx)
            .await
            .map_err(|_| Error::Uncertain)?
            .map_err(|_| Error::Inactive)?
    }
    pub async fn execute(
        self: &Arc<Self>,
        id: Uuid,
        bot: Uuid,
        turn: Uuid,
        action: Option<Uuid>,
        command: Command,
    ) -> Result<Value, Error> {
        command.validate()?;
        self.request(id, bot, turn, action, Operation::Command(command))
            .await
    }
    pub async fn send(
        self: &Arc<Self>,
        id: Uuid,
        bot: Uuid,
        turn: Uuid,
        action: Uuid,
        message: SendMessage,
    ) -> Result<Value, Error> {
        self.request(id, bot, turn, Some(action), Operation::Send(message))
            .await
    }
    async fn worker_loop(self: Arc<Self>, id: Uuid, inbox: Inbox<WorkerRequest>) {
        let Inbox {
            mut requests,
            mut changed,
            stop,
        } = inbox;
        loop {
            changed.borrow_and_update();
            let loaded = async {
                let c = store::connection(&self.db, id).await?;
                let credential = store::credential(&self.db, &self.key, &c).await?;
                let session = providers::Session::open(&self.db, &c, credential).await?;
                Ok::<_, Error>((c, session))
            }
            .await;
            let (c, session) = match loaded {
                Ok(pair) => pair,
                Err(_) => break,
            };
            let session = Arc::new(session);
            let listener_session = session.clone();
            let inbox_stop = stop.child_token();
            let running = inbox_stop.clone();
            let manager = self.clone();
            let account = c.clone();
            let inbox = tokio::spawn(async move {
                if account.state == ConnectionState::Active {
                    manager.inbox(account, listener_session, running).await;
                }
            });
            let reload = loop {
                tokio::select! {
                    biased;
                    _ = stop.cancelled() => break false,
                    result = changed.changed() => {
                        if result.is_err() {
                            break false;
                        }
                        break true;
                    },
                    request = requests.recv() => {
                        let Some(message) = request else { break false };
                        let (request, mut reply) = match message {
                            WorkerRequest::Discover { generation, reply } => {
                                if generation != c.generation {
                                    let _ = reply.send(Err(Error::Inactive));
                                    continue;
                                }
                                let (result, reload) = tokio::select! {
                                    biased;
                                    _ = stop.cancelled() => (Err(Error::Inactive), true),
                                    _ = changed.changed() => (Err(Error::Inactive), true),
                                    result = self.discover_session(&c, &session) => (result, false),
                                };
                                let _ = reply.send(result);
                                if reload { break true; }
                                continue;
                            }
                            WorkerRequest::Resolve { generation, username, mut reply } => {
                                if generation != c.generation || c.state != ConnectionState::Active {
                                    let _ = reply.send(Err(Error::Inactive));
                                    continue;
                                }
                                let (result, reload) = tokio::select! {
                                    biased;
                                    _ = stop.cancelled() => (Err(Error::Inactive), true),
                                    _ = changed.changed() => (Err(Error::Inactive), true),
                                    _ = reply.closed() => continue,
                                    result = self.resolve_session(&c, &session, &username) => (result, false),
                                };
                                let _ = reply.send(result);
                                if reload { break true; }
                                continue;
                            }
                            WorkerRequest::Action(request, reply) => (request, reply),
                        };
                        if request.generation != c.generation || c.state != ConnectionState::Active {
                            let _ = reply.send(Err(Error::Inactive));
                            continue;
                        }
                        let (result, reload) = tokio::select! {
                            biased;
                            _ = stop.cancelled() => (Err(Error::Inactive), true),
                            _ = changed.changed() => (Err(Error::Inactive), true),
                            _ = request.cancel.cancelled() => (Err(Error::Inactive), false),
                            // The caller timed out or went away: its turn may
                            // already have moved on.
                            _ = reply.closed() => (Err(Error::Inactive), false),
                            result = self.dispatch(&c, &session, &request) => (result, false),
                        };
                        if result.is_err()
                            && request.operation.mutates()
                            && let Some(action) = request.action
                        {
                            let _ = store::uncertain(&self.db, c.id, Some(action)).await;
                        }
                        let _ = reply.send(result);
                        if reload {
                            break true;
                        }
                    }
                };
            };
            inbox_stop.cancel();
            let _ = inbox.await;
            let _ = store::uncertain(&self.db, id, None).await;
            if !reload {
                break;
            }
        }
        while let Ok(r) = requests.try_recv() {
            r.reject();
        }
    }
    async fn dispatch(
        &self,
        c: &Connection,
        session: &providers::Session,
        r: &Request,
    ) -> Result<Value, Error> {
        let mut conn = self.db.acquire().await?;
        let access = store::authorize(
            &mut conn,
            c,
            r.bot,
            r.turn,
            r.operation.destination(),
            r.operation.mutates(),
            r.operation.sends(),
        )
        .await?;
        drop(conn);
        if r.operation.mutates() {
            let id = r
                .action
                .ok_or(Error::Invalid("Mutations require a stable action_id."))?;
            if let Start::Existing(result) = store::begin_action(
                &self.db,
                c,
                store::Action {
                    bot: r.bot,
                    turn: r.turn,
                    id,
                    destination: r.operation.destination(),
                    payload: &r.operation.payload(),
                    send: r.operation.sends(),
                },
            )
            .await?
            {
                return Ok(result);
            }
        }
        let result = match &r.operation {
            Operation::Command(Command::Conversations) => {
                let list = store::destinations(&self.db, c.id).await?;
                Ok(
                    json!({"destinations":list.into_iter().filter(|d|access.allows(&d.id)).collect::<Vec<_>>()}),
                )
            }
            Operation::Command(Command::History {
                destination,
                before,
                limit,
            }) if c.provider.local_history() => {
                store::local_messages(&self.db, c.id, destination, before.as_deref(), None, *limit)
                    .await
            }
            Operation::Command(Command::Search {
                destination,
                query,
                limit,
            }) => {
                store::local_messages(&self.db, c.id, destination, None, Some(query), *limit).await
            }
            Operation::Command(Command::Message {
                destination,
                message_id,
            }) if c.provider.local_history() => {
                let row:Option<(String,String)>=sqlx::query_as("SELECT author_id,body FROM social_messages WHERE connection_id=?1 AND destination=?2 AND message_id=?3").bind(c.id).bind(destination).bind(message_id).fetch_optional(&self.db).await?;
                row.map(|(author, body)| json!({"id":message_id,"author_id":author,"body":body}))
                    .ok_or(Error::NotFound)
            }
            Operation::Command(cmd) => self.transport.execute(session, cmd).await,
            Operation::Send(SendMessage {
                destination,
                body,
                reply_to,
                files,
            }) => {
                let result = self
                    .transport
                    .send(session, destination, body, reply_to.as_deref(), files)
                    .await;
                if let Ok(value) = &result {
                    let remote = value
                        .get("id")
                        .or_else(|| value.get("message_id"))
                        .map(|v| {
                            v.as_str()
                                .map(str::to_owned)
                                .unwrap_or_else(|| v.to_string())
                        });
                    if let Some(remote) = remote {
                        sqlx::query("INSERT OR IGNORE INTO social_sent_messages(connection_id,destination,message_id) VALUES(?1,?2,?3)").bind(c.id).bind(destination).bind(remote).execute(&self.db).await?;
                    }
                }
                result
            }
        };
        let result = match result {
            Ok(value)
                if serde_json::to_vec(&value).map_or(true, |bytes| bytes.len() > 256 * 1024) =>
            {
                Err(if r.operation.mutates() {
                    Error::Uncertain
                } else {
                    Error::Invalid("The result is too large. Request a smaller page.")
                })
            }
            other => other,
        };
        if r.operation.mutates() {
            return store::finish_action(
                &self.db,
                c.id,
                r.action.expect("validated action"),
                &result,
            )
            .await;
        }
        let mut conn = self.db.acquire().await?;
        store::authorize(
            &mut conn,
            c,
            r.bot,
            r.turn,
            r.operation.destination(),
            false,
            false,
        )
        .await?;
        result
    }
    async fn inbox(
        &self,
        c: Connection,
        session: Arc<providers::Session>,
        stop: CancellationToken,
    ) {
        let mut failures = 0;
        loop {
            if stop.is_cancelled() {
                return;
            }
            let started = tokio::time::Instant::now();
            let result = self.inbox_once(&c, &session, stop.clone()).await;
            if stop.is_cancelled() {
                return;
            }
            failures = next_failures(failures, started.elapsed());
            let health = Health::after(&result);
            let delay = retry_delay(failures);
            if let Err(error) = &result {
                tracing::warn!(connection = %c.id, provider = c.provider.name(), %error, failures, retry_in = ?delay, "social inbox stopped");
            }
            let _ = store::set_health(&self.db, &c, health).await;
            if !health.retries() {
                return;
            }
            tokio::select! {_=stop.cancelled()=>return,_=tokio::time::sleep(delay)=>{}}
        }
    }
    async fn inbox_once(
        &self,
        c: &Connection,
        session: &providers::Session,
        stop: CancellationToken,
    ) -> Result<(), Error> {
        let offset: i64 =
            sqlx::query_scalar("SELECT poll_offset FROM social_connections WHERE id=?1")
                .bind(c.id)
                .fetch_one(&self.db)
                .await?;
        let (tx, mut rx) = mpsc::channel::<Envelope>(16);
        let listening = stop.child_token();
        let listen = self
            .transport
            .listen(c, session, offset, tx, listening.clone());
        tokio::pin!(listen);
        // A refused poll fails at once; one that stays open or delivers a
        // message is connected.
        let settled = tokio::time::sleep(LISTEN_SETTLE);
        tokio::pin!(settled);
        let mut connected = false;
        let result = loop {
            let event = tokio::select! {
                biased;
                _ = stop.cancelled() => break Ok(()),
                r = &mut listen => return r,
                () = &mut settled, if !connected => None,
                event = rx.recv() => match event {
                    Some(event) => Some(event),
                    None => break Ok(()),
                },
            };
            if let Err(error) = self.received(c, &mut connected, event).await {
                break Err(error);
            }
        };
        // The listener shuts its client down itself; dropping it mid-flight
        // would abort the client without flushing its state.
        listening.cancel();
        drop(rx);
        if tokio::time::timeout(LISTEN_SHUTDOWN, listen).await.is_err() {
            tracing::warn!(connection = %c.id, "a social listener did not stop in time");
        }
        result
    }
    async fn received(
        &self,
        c: &Connection,
        connected: &mut bool,
        event: Option<Envelope>,
    ) -> Result<(), Error> {
        if !*connected {
            *connected = true;
            store::set_health(&self.db, c, Health::Connected).await?;
        }
        if let Some(event) = event {
            store::record(&self.db, c, &event.incoming, event.next_offset).await?;
            let _ = event.ack.send(());
        }
        Ok(())
    }
    pub async fn run(self: Arc<Self>, stop: CancellationToken) {
        if let Err(error) = store::sweep_devices(&self.db).await {
            tracing::warn!(%error, "could not delete abandoned device stores");
        }
        if let Ok(list) = store::connections(&self.db).await {
            for c in list {
                let _ = self.worker(c.id).await;
            }
        }
        stop.cancelled().await;
        self.pairings
            .call(|pairings| pairings.values().for_each(|live| live.stop.cancel()))
            .await;
        self.workers.shutdown().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_inbox_that_keeps_failing_backs_off_to_fifteen_minutes() {
        let delays: Vec<u64> = [1, 2, 3, 4, 5, 6, 7, 8, 1000]
            .map(|n| retry_delay(n).as_secs())
            .into();
        assert_eq!(delays, [10, 20, 40, 80, 160, 320, 640, 900, 900]);
    }

    #[test]
    fn only_a_listen_that_outlasts_its_wait_resets_the_backoff() {
        let secs = Duration::from_secs;
        assert_eq!(next_failures(0, secs(0)), 1);
        assert_eq!(next_failures(3, secs(1)), 4);
        assert_eq!(next_failures(3, secs(40)), 4, "a 40 s poll timeout");
        assert_eq!(next_failures(4, secs(40)), 5);
        assert_eq!(next_failures(6, secs(3600)), 1, "an hour connected");
    }
}
