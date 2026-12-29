//! Test fixtures for code that runs as the app runs it: an engine that
//! polls the tasks `spawn` starts, and a server on a loopback port whose
//! answers the test gives, request by request.

use std::cell::RefCell;
use std::future::Future;
use std::panic::AssertUnwindSafe;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures_util::FutureExt as _;
use nsh_core::element::{NoEvent, Root, Scope};
use nsh_core::prelude::*;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::sync::{mpsc, oneshot};

/// A hang guard: each step settles long before it.
pub(crate) const SETTLE: Duration = Duration::from_secs(30);

type Scenario = Pin<Box<dyn Future<Output = ()>>>;

thread_local! {
    static SCENARIO: RefCell<Option<Scenario>> = RefCell::default();
}

/// Mounted once: spawns the test's scenario under its own owner.
struct Start;

impl nsh_core::element::Component for Start {
    type Props = ();
    type Event = NoEvent;

    fn view(_: (), _: Scope<NoEvent>) -> impl IntoElement {
        if let Some(scenario) = SCENARIO.with(|s| s.borrow_mut().take()) {
            spawn(scenario);
        }
        ""
    }
}

/// Runs `scenario` as a task of an engine without a window, polling the
/// engine's tasks on this thread until it ends, and returns what it gave.
/// Panics past [`SETTLE`], or when the scenario panics.
pub(crate) fn run<T: 'static>(scenario: impl Future<Output = T> + 'static) -> T {
    let net = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .unwrap();
    let mut core = nsh_core::Core::new(
        nsh_core::ApproxTextEngine,
        nsh_core::Size::new(nsh_core::Points(400.0), nsh_core::Points(800.0)),
    );
    core.set_task_runtime(net.handle().clone());
    let (woken, wake) = std::sync::mpsc::channel();
    core.set_task_notify(Arc::new(move || {
        let _ = woken.send(());
    }));
    let out = Rc::new(RefCell::new(None));
    let slot = out.clone();
    SCENARIO.with(|s| {
        *s.borrow_mut() = Some(Box::pin(async move {
            // A failed assertion fails the test now, not at the deadline.
            let value = AssertUnwindSafe(scenario).catch_unwind().await;
            *slot.borrow_mut() = Some(value);
        }))
    });
    core.mount_root(&Root::new::<Start>(|| ()));
    let deadline = Instant::now() + SETTLE;
    loop {
        let _ = core.commit();
        core.run_component_tasks();
        if let Some(value) = out.borrow_mut().take() {
            return value.unwrap_or_else(|panic| std::panic::resume_unwind(panic));
        }
        assert!(
            Instant::now() < deadline,
            "the scenario settles within {SETTLE:?}"
        );
        // Timers fire on the next round, so wake now and then for them.
        let _ = wake.recv_timeout(Duration::from_millis(10));
    }
}

/// Waits, as a task, until `ready` holds; panics past [`SETTLE`].
pub(crate) async fn until(what: &str, mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + SETTLE;
    while !ready() {
        assert!(Instant::now() < deadline, "{what} within {SETTLE:?}");
        timer(Duration::from_millis(5)).await;
    }
}

/// A request the server got.
#[derive(Debug)]
pub(crate) struct Received {
    pub(crate) method: String,
    /// With its query.
    pub(crate) path: String,
    pub(crate) body: serde_json::Value,
}

/// What the server answers: a status and its JSON body.
pub(crate) type Answer = (u16, serde_json::Value);

/// A server on a loopback port. Each request `answers` takes is handed to
/// the test with a slot for its answer; any other gets `fallback`'s.
pub(crate) struct Server {
    pub(crate) origin: String,
    asked: mpsc::UnboundedReceiver<(Received, oneshot::Sender<Answer>)>,
    _net: tokio::runtime::Runtime,
}

impl Server {
    pub(crate) fn start(
        answers: impl Fn(&Received) -> bool + Send + Sync + 'static,
        fallback: impl Fn(&Received) -> Answer + Send + Sync + 'static,
    ) -> Self {
        let net = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let listener = net
            .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
            .unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let (ask, asked) = mpsc::unbounded_channel();
        let rules = Arc::new((answers, fallback));
        net.spawn(async move {
            while let Ok((tcp, _)) = listener.accept().await {
                let (ask, rules) = (ask.clone(), rules.clone());
                tokio::spawn(async move {
                    let mut tcp = tcp;
                    let Some(received) = read(&mut tcp).await else {
                        return;
                    };
                    let (status, body) = if (rules.0)(&received) {
                        let (answer, answered) = oneshot::channel();
                        if ask.send((received, answer)).is_err() {
                            return;
                        }
                        match answered.await {
                            Ok(answer) => answer,
                            Err(_) => return,
                        }
                    } else {
                        (rules.1)(&received)
                    };
                    let body = body.to_string();
                    let head = format!(
                        "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\n\
                         content-length: {}\r\nconnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = tcp.write_all(head.as_bytes()).await;
                    let _ = tcp.write_all(body.as_bytes()).await;
                    let _ = tcp.shutdown().await;
                });
            }
        });
        Self {
            origin,
            asked,
            _net: net,
        }
    }

    /// The next request the test answers, and the slot for its answer
    /// ([`run`] guards the wait).
    pub(crate) async fn next(&mut self) -> (Received, oneshot::Sender<Answer>) {
        self.asked.recv().await.expect("the server runs")
    }

    /// Whether a request the test answers came and waits.
    pub(crate) fn waiting(&mut self) -> bool {
        !self.asked.is_empty()
    }
}

async fn read(tcp: &mut tokio::net::TcpStream) -> Option<Received> {
    let mut data = Vec::new();
    let mut chunk = [0u8; 4096];
    let end = loop {
        if let Some(at) = data.windows(4).position(|w| w == b"\r\n\r\n") {
            break at + 4;
        }
        let n = tcp.read(&mut chunk).await.ok()?;
        if n == 0 {
            return None;
        }
        data.extend_from_slice(&chunk[..n]);
    };
    let head = String::from_utf8_lossy(&data[..end]).into_owned();
    let mut lines = head.split("\r\n");
    let mut start = lines.next()?.split(' ');
    let (method, path) = (start.next()?.to_owned(), start.next()?.to_owned());
    let length = lines
        .filter_map(|line| line.split_once(':'))
        .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, value)| value.trim().parse::<usize>().ok())
        .unwrap_or(0);
    while data.len() < end + length {
        let n = tcp.read(&mut chunk).await.ok()?;
        if n == 0 {
            return None;
        }
        data.extend_from_slice(&chunk[..n]);
    }
    let body = serde_json::from_slice(&data[end..end + length]).unwrap_or_default();
    Some(Received { method, path, body })
}

/// An owner key the server takes.
pub(crate) const KEY: &str = "TTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTT";

/// The server's error body.
pub(crate) fn error(code: &str, message: &str) -> serde_json::Value {
    serde_json::json!({"error": {"code": code, "message": message, "request_id": null}})
}

/// Connects the session to `server`, as the app does at launch.
pub(crate) fn connect(server: &Server) {
    let profile = crate::server::Profile::parse(&server.origin, KEY).unwrap();
    crate::session::resume(profile).unwrap();
}
