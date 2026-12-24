//! A bot's live desktop over a WebSocket: PNG frames, the guest's cursor
//! and status messages come in; mode, pointer, keys, release and clipboard
//! text go out. Frames decode on the network runtime's blocking pool, and
//! only the newest frame that arrived during a decode is decoded next, so a
//! slow decode skips stale frames instead of falling behind the screen.
//! Adapted from the gpui app's `api/desktop.rs`, with frames as RGBA for
//! NSH's `ImageSrc::rgba`.

use std::io::Cursor;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use else_client::api::{Client, ClientError};
use else_wire::computers::{DesktopMode, ServerEvent};
use futures_util::{SinkExt as _, StreamExt as _};
use image::{ImageDecoder as _, ImageReader};
use serde::Serialize;
use tokio::sync::{mpsc, watch};
use tokio_tungstenite::tungstenite::{Error as WsError, Message};
use uuid::Uuid;

const MAX_PNG_BYTES: usize = 8 * 1024 * 1024;
const MAX_DIMENSION: u32 = 4096;
const MAX_PIXELS: u64 = 8 * 1024 * 1024;
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);
/// The most clipboard text the desktop takes at once, in UTF-8 bytes.
pub const MAX_CLIPBOARD_BYTES: usize = 256 * 1024;
/// The longest text typed at once; longer ones are refused with a notice
/// instead of being cut.
pub const MAX_TEXT_CHARS: usize = 4096;

/// What the viewer sends the guest.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Command {
    Mode {
        mode: DesktopMode,
    },
    Pointer {
        x: u16,
        y: u16,
        buttons: u8,
    },
    Key {
        key: u32,
        down: bool,
    },
    Release,
    Clipboard {
        text: String,
    },
    /// Text an input method committed. It goes as a press and release of
    /// each character's key, so it has no message of its own.
    #[serde(skip)]
    Text(String),
}

/// One decoded screen: straight RGBA, rows top to bottom.
#[derive(Clone)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub pixels: Arc<[u8]>,
}

impl std::fmt::Debug for Frame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Frame({}x{})", self.width, self.height)
    }
}

/// What the desktop reports.
#[derive(Debug)]
pub enum Event {
    Size {
        width: u16,
        height: u16,
    },
    Frame(Frame),
    Mode(DesktopMode),
    /// The guest's cursor while the owner controls, as a CSS cursor name
    /// NSH knows; frames then leave it out.
    Cursor(&'static str),
    /// The stream ended; why.
    Error(String),
    /// The computer stopped; the stream ended.
    Asleep,
    /// A refusal that leaves the stream open (control in use, clipboard too
    /// large).
    Notice(String),
}

/// The viewer's half of an open stream. Cloning it shares the stream.
#[derive(Clone)]
pub struct Commands {
    queue: mpsc::Sender<(u64, Command)>,
    motion: watch::Sender<Option<(u64, Command)>>,
    sequence: Arc<AtomicU64>,
    cancel: watch::Sender<bool>,
}

impl Commands {
    /// Queues `command`; false when the queue was full, which ends the
    /// stream rather than dropping a release.
    pub fn send(&self, command: Command) -> bool {
        if *self.cancel.borrow() {
            return false;
        }
        let sequence = self.sequence.fetch_add(1, Ordering::Relaxed);
        if self.queue.try_send((sequence, command)).is_err() {
            self.cancel.send_replace(true);
            return false;
        }
        true
    }

    /// Moves the pointer: only the newest move waits, so moves never fill
    /// the queue that releases need.
    pub fn move_pointer(&self, x: u16, y: u16, buttons: u8) {
        let sequence = self.sequence.fetch_add(1, Ordering::Relaxed);
        self.motion
            .send_replace(Some((sequence, Command::Pointer { x, y, buttons })));
    }

    /// Commands with no stream behind them, and what they queue.
    #[cfg(test)]
    pub fn detached() -> (Self, mpsc::Receiver<(u64, Command)>) {
        Self::detached_with_capacity(64)
    }

    #[cfg(test)]
    pub fn detached_with_capacity(capacity: usize) -> (Self, mpsc::Receiver<(u64, Command)>) {
        let (queue, sent) = mpsc::channel(capacity);
        let (motion, _) = watch::channel(None);
        let (cancel, _) = watch::channel(false);
        let commands = Self {
            queue,
            motion,
            sequence: Arc::new(AtomicU64::new(1)),
            cancel,
        };
        (commands, sent)
    }
}

/// The keysym that types `ch`; none for control characters the guest
/// cannot take as text.
fn text_keysym(ch: char) -> Option<u32> {
    use xkeysym::Keysym;
    let keysym = match ch {
        '\n' | '\r' => Keysym::Return,
        ch if ch.is_control() && ch != '\t' => return None,
        ch => Keysym::from_char(ch),
    };
    Some(keysym.raw())
}

/// An open stream: send through `commands`, read `events`. Dropping both
/// closes it.
pub struct Stream {
    pub commands: Commands,
    pub events: mpsc::Receiver<Event>,
}

/// The CSS cursor NSH shows for a cursor name the server sends; the arrow
/// for names it does not know.
pub fn cursor(style: &str) -> &'static str {
    const KNOWN: [&str; 21] = [
        "pointer",
        "text",
        "vertical-text",
        "crosshair",
        "grab",
        "grabbing",
        "not-allowed",
        "copy",
        "alias",
        "context-menu",
        "ew-resize",
        "ns-resize",
        "nesw-resize",
        "nwse-resize",
        "col-resize",
        "row-resize",
        "n-resize",
        "s-resize",
        "e-resize",
        "w-resize",
        "move",
    ];
    KNOWN
        .into_iter()
        .find(|known| *known == style)
        .unwrap_or("default")
}

fn valid_dimensions(width: u32, height: u32) -> bool {
    width > 0
        && height > 0
        && width <= MAX_DIMENSION
        && height <= MAX_DIMENSION
        && u64::from(width) * u64::from(height) <= MAX_PIXELS
}

/// Decodes a PNG frame of the announced size into RGBA.
pub fn decode(bytes: &[u8], expected: Option<(u16, u16)>) -> Result<Frame, String> {
    if bytes.len() > MAX_PNG_BYTES {
        return Err("The desktop frame exceeds the image limit.".into());
    }
    let mut reader = ImageReader::with_format(Cursor::new(bytes), image::ImageFormat::Png);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_DIMENSION);
    limits.max_image_height = Some(MAX_DIMENSION);
    limits.max_alloc = Some(MAX_PIXELS * 8);
    reader.limits(limits);
    let decoder = reader
        .into_decoder()
        .map_err(|_| "The desktop sent an invalid PNG frame.")?;
    let (width, height) = decoder.dimensions();
    if !valid_dimensions(width, height)
        || expected.map(|(w, h)| (u32::from(w), u32::from(h))) != Some((width, height))
    {
        return Err("The desktop frame has unexpected dimensions.".into());
    }
    let pixels = image::DynamicImage::from_decoder(decoder)
        .map_err(|_| "The desktop sent an invalid PNG frame.")?
        .into_rgba8()
        .into_raw();
    Ok(Frame {
        width,
        height,
        pixels: pixels.into(),
    })
}

type Decoding = tokio::task::JoinHandle<Result<Frame, String>>;

fn decode_later(
    bytes: tokio_tungstenite::tungstenite::Bytes,
    expected: Option<(u16, u16)>,
) -> Decoding {
    tokio::task::spawn_blocking(move || decode(&bytes, expected))
}

async fn decoded(task: &mut Option<Decoding>) -> Result<Frame, String> {
    let Some(handle) = task else {
        return std::future::pending().await;
    };
    let frame = handle
        .await
        .map_err(|_| "Cannot decode the desktop frame.".to_owned());
    *task = None;
    frame?
}

/// Opens `bot`'s desktop, waking its computer first when `wake`.
pub fn open(client: Arc<Client>, bot: Uuid, wake: bool) -> Stream {
    let (queue, command_rx) = mpsc::channel(64);
    let (motion, motion_rx) = watch::channel(None);
    let (cancel, cancel_rx) = watch::channel(false);
    let (event_tx, events) = mpsc::channel(2);
    client.runtime().spawn({
        let client = client.clone();
        async move {
            let result = run(
                &client, bot, wake, command_rx, motion_rx, cancel_rx, &event_tx,
            )
            .await;
            if let Err(error) = result {
                let _ =
                    tokio::time::timeout(WRITE_TIMEOUT, event_tx.send(Event::Error(error))).await;
            }
        }
    });
    Stream {
        commands: Commands {
            queue,
            motion,
            sequence: Arc::new(AtomicU64::new(1)),
            cancel,
        },
        events,
    }
}

fn stream_url(client: &Client, bot: Uuid, wake: bool) -> String {
    let ws = client.origin().ws_url();
    let base = ws.strip_suffix("/v1/ws").unwrap_or(&ws);
    let query = if wake {
        "mode=watch&wake=true&cursor=native"
    } else {
        "mode=watch&cursor=native"
    };
    format!("{base}/v1/bots/{bot}/desktop/stream?{query}")
}

const FULL: &str = "Desktop input stopped because its queue was full.";

async fn run(
    client: &Client,
    bot: Uuid,
    wake: bool,
    mut commands: mpsc::Receiver<(u64, Command)>,
    mut motion: watch::Receiver<Option<(u64, Command)>>,
    mut cancel: watch::Receiver<bool>,
    events: &mpsc::Sender<Event>,
) -> Result<(), String> {
    client
        .verify_transport()
        .await
        .map_err(|err| err.to_string())?;
    let request = client.ws_request(&stream_url(client, bot, wake));
    let config = tokio_tungstenite::tungstenite::protocol::WebSocketConfig::default()
        .max_message_size(Some(MAX_PNG_BYTES))
        .max_frame_size(Some(MAX_PNG_BYTES));
    let connected = tokio::select! {
        biased;
        _ = events.closed() => return Ok(()),
        _ = cancel.changed() => return Ok(()),
        result = tokio::time::timeout(
            Duration::from_secs(90),
            tokio_tungstenite::connect_async_tls_with_config(
                request,
                Some(config),
                false,
                Some(client.ws_connector()),
            ),
        ) => result,
    };
    let mut socket = match connected {
        Ok(Ok((socket, _))) => socket,
        Ok(Err(WsError::Http(response))) => {
            if response.status() == 401 {
                return Err(ClientError::Unauthorized.to_string());
            }
            return Err(format!(
                "Cannot open the desktop (HTTP {}).",
                response.status()
            ));
        }
        Ok(Err(_)) => return Err("Cannot connect to the bot's desktop.".into()),
        Err(_) => return Err("The bot's desktop did not wake in time. Try again.".into()),
    };
    let mut dimensions = None;
    let mut mode = DesktopMode::Watch;
    macro_rules! deliver {
        ($event:expr) => {
            tokio::select! {
                biased;
                _ = events.closed() => return Ok(()),
                _ = cancel.changed() => return Err(FULL.into()),
                result = events.send($event) => if result.is_err() { return Ok(()) },
            }
        };
    }
    macro_rules! send {
        ($message:expr) => {
            tokio::select! {
                biased;
                _ = events.closed() => return Ok(()),
                _ = cancel.changed() => return Err(FULL.into()),
                result = tokio::time::timeout(WRITE_TIMEOUT, socket.send($message)) => {
                    if !matches!(result, Ok(Ok(()))) {
                        return Err("The desktop connection stopped responding.".into());
                    }
                },
            }
        };
    }
    let mut last_sequence = 0;
    let mut decoding: Option<Decoding> = None;
    let mut newest = None;
    // The keys left of a text being typed. Later input waits for them, while
    // frames, a loss of control and the stream's end do not.
    let mut typing: Option<std::vec::IntoIter<u32>> = None;
    loop {
        tokio::select! {
            biased;
            _ = events.closed() => return Ok(()),
            _ = cancel.changed() => return Err(FULL.into()),
            command = commands.recv(), if typing.is_none() => {
                let Some((sequence, command)) = command else { return Ok(()) };
                last_sequence = sequence;
                // Input reaches the guest only while the owner controls it.
                if matches!(command, Command::Pointer { .. } | Command::Key { .. } | Command::Clipboard { .. })
                    && mode != DesktopMode::Control
                {
                    continue;
                }
                if let Command::Text(text) = &command {
                    if mode == DesktopMode::Control {
                        let keys: Vec<u32> = text.chars().filter_map(text_keysym).collect();
                        typing = Some(keys.into_iter());
                    }
                    continue;
                }
                let text = serde_json::to_string(&command).expect("a desktop command serializes");
                send!(Message::Text(text.into()));
            },
            changed = motion.changed(), if typing.is_none() => {
                if changed.is_err() { return Ok(()); }
                let pending = motion.borrow_and_update().clone();
                if let Some((sequence, command)) = pending.filter(|(sequence, _)| *sequence > last_sequence) {
                    last_sequence = sequence;
                    if mode == DesktopMode::Control {
                        let text = serde_json::to_string(&command).expect("a desktop command serializes");
                        send!(Message::Text(text.into()));
                    }
                }
            },
            message = tokio::time::timeout(
                if dimensions.is_none() { Duration::from_secs(210) } else { Duration::from_secs(45) },
                socket.next(),
            ) => {
                match message {
                    Ok(Some(Ok(Message::Text(text)))) => {
                        if text.len() > 64 * 1024 {
                            return Err("The desktop sent an oversized status message.".into());
                        }
                        let event: ServerEvent = serde_json::from_str(&text)
                            .map_err(|_| "The desktop sent an invalid status message.")?;
                        match event {
                            ServerEvent::Size { width, height } => {
                                if !valid_dimensions(u32::from(width), u32::from(height)) {
                                    return Err("The desktop size exceeds the image limit.".into());
                                }
                                if dimensions != Some((width, height)) {
                                    if let Some(stale) = decoding.take() {
                                        stale.abort();
                                    }
                                    newest = None;
                                }
                                dimensions = Some((width, height));
                                deliver!(Event::Size { width, height });
                            },
                            ServerEvent::Mode { mode: acknowledged } => {
                                mode = acknowledged;
                                deliver!(Event::Mode(mode));
                            },
                            ServerEvent::Cursor { style } => deliver!(Event::Cursor(cursor(&style))),
                            ServerEvent::Error { code, message } => {
                                if matches!(code.as_str(), "computer_stopped" | "computer_not_running") {
                                    deliver!(Event::Asleep);
                                    return Ok(());
                                }
                                if matches!(
                                    code.as_str(),
                                    "control_in_use" | "control_failed" | "invalid_message" | "clipboard_too_large" | "clipboard_unsupported"
                                ) {
                                    deliver!(Event::Notice(message));
                                } else {
                                    return Err(message);
                                }
                            },
                            ServerEvent::Unknown => {},
                        }
                    },
                    Ok(Some(Ok(Message::Binary(bytes)))) => {
                        if decoding.is_some() {
                            newest = Some((bytes, dimensions));
                        } else {
                            decoding = Some(decode_later(bytes, dimensions));
                        }
                    },
                    Ok(Some(Ok(Message::Ping(bytes)))) => send!(Message::Pong(bytes)),
                    Ok(Some(Ok(Message::Close(_)))) | Ok(None) => {
                        return Err("The desktop connection closed. Click to reconnect.".into());
                    },
                    Ok(Some(Err(_))) | Err(_) => {
                        return Err("The desktop connection stopped responding.".into());
                    },
                    Ok(Some(Ok(_))) => {},
                }
            },
            frame = decoded(&mut decoding) => {
                let frame = frame?;
                decoding = newest.take().map(|(bytes, expected)| decode_later(bytes, expected));
                deliver!(Event::Frame(frame));
            },
            () = std::future::ready(()), if typing.is_some() => {
                let next = typing.as_mut().and_then(Iterator::next);
                let Some(key) = next.filter(|_| mode == DesktopMode::Control) else {
                    typing = None;
                    continue;
                };
                for down in [true, false] {
                    let text = serde_json::to_string(&Command::Key { key, down })
                        .expect("a desktop command serializes");
                    send!(Message::Text(text.into()));
                }
            },
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use else_client::origin::{Origin, OwnerToken};
    use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};

    pub(crate) fn png(width: u32, height: u32, pixels: Vec<u8>) -> Vec<u8> {
        let mut bytes = Cursor::new(Vec::new());
        image::RgbaImage::from_raw(width, height, pixels)
            .unwrap()
            .write_to(&mut bytes, image::ImageFormat::Png)
            .unwrap();
        bytes.into_inner()
    }

    fn client(origin: Origin) -> Arc<Client> {
        let token = OwnerToken::parse(&"T".repeat(43)).unwrap();
        Arc::new(Client::new(origin, &token, tokio::runtime::Handle::current()).unwrap())
    }

    async fn listen() -> (tokio::net::TcpListener, Origin) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = Origin::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
        (listener, origin)
    }

    #[test]
    fn a_frame_decodes_to_rgba_of_its_announced_size() {
        let bytes = png(1, 1, vec![10, 20, 30, 255]);
        let frame = decode(&bytes, Some((1, 1))).unwrap();
        assert_eq!(&*frame.pixels, &[10, 20, 30, 255]);
        assert!(decode(&bytes, Some((2, 1))).is_err());
        assert!(decode(&bytes, None).is_err());
        assert!(decode(b"invalid PNG", Some((1, 1))).is_err());
        assert!(decode(&vec![0; MAX_PNG_BYTES + 1], Some((1, 1))).is_err());
    }

    #[test]
    fn guest_cursor_names_pass_through_and_unknown_ones_are_the_arrow() {
        assert_eq!(cursor("pointer"), "pointer");
        assert_eq!(cursor("nwse-resize"), "nwse-resize");
        assert_eq!(cursor("wait"), "default");
        assert_eq!(cursor("url(evil)"), "default");
    }

    #[tokio::test]
    async fn a_long_text_commit_is_typed_in_order_before_later_input() {
        let (listener, origin) = listen().await;
        let server = tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
            let mut received = Vec::new();
            loop {
                let text = ws.next().await.unwrap().unwrap().into_text().unwrap();
                if text.contains(r#""type":"mode""#) {
                    ws.send(Message::Text(text.clone())).await.unwrap();
                }
                let done = received.len() > 1 && text == r#"{"type":"mode","mode":"control"}"#;
                received.push(text.to_string());
                if done {
                    return received;
                }
            }
        });
        let mut stream = super::open(client(origin), Uuid::new_v4(), false);
        let control = || Command::Mode {
            mode: DesktopMode::Control,
        };
        let watch = Command::Mode {
            mode: DesktopMode::Watch,
        };
        let commit = format!("{}é漢\n", "ab".repeat(60));
        assert!(stream.commands.send(control()));
        assert!(matches!(
            stream.events.recv().await,
            Some(Event::Mode(DesktopMode::Control))
        ));
        assert!(stream.commands.send(Command::Text(commit)));
        assert!(stream.commands.send(Command::Release));
        assert!(stream.commands.send(watch));
        assert!(matches!(
            stream.events.recv().await,
            Some(Event::Mode(DesktopMode::Watch))
        ));
        assert!(
            stream
                .commands
                .send(Command::Text("ignored while watching".into()))
        );
        assert!(stream.commands.send(control()));
        let received = server.await.unwrap();

        let tap = |key: u32| {
            [true, false].map(|down| format!(r#"{{"type":"key","key":{key},"down":{down}}}"#))
        };
        let mut expected = vec![r#"{"type":"mode","mode":"control"}"#.to_owned()];
        for _ in 0..60 {
            expected.extend(tap(0x61));
            expected.extend(tap(0x62));
        }
        expected.extend(tap(0xe9));
        expected.extend(tap(0x0100_6f22));
        expected.extend(tap(0xff0d));
        expected.push(r#"{"type":"release"}"#.to_owned());
        expected.push(r#"{"type":"mode","mode":"watch"}"#.to_owned());
        expected.push(r#"{"type":"mode","mode":"control"}"#.to_owned());
        assert_eq!(received, expected);
    }

    #[tokio::test]
    async fn saturated_input_cancels_instead_of_dropping_a_release() {
        let (queue, mut rx) = mpsc::channel(1);
        let (cancel, cancel_rx) = watch::channel(false);
        let (motion, _motion_rx) = watch::channel(None);
        let commands = Commands {
            queue,
            motion,
            sequence: Arc::new(AtomicU64::new(1)),
            cancel,
        };
        assert!(commands.send(Command::Key {
            key: 65,
            down: true
        }));
        assert!(!commands.send(Command::Key {
            key: 65,
            down: false
        }));
        assert!(*cancel_rx.borrow());
        rx.recv().await.unwrap();
        assert!(!commands.send(Command::Release));
    }

    #[tokio::test]
    async fn pointer_motion_leaves_room_for_releases() {
        let (queue, mut rx) = mpsc::channel(2);
        let (cancel, cancel_rx) = watch::channel(false);
        let (motion, _motion_rx) = watch::channel(None);
        let commands = Commands {
            queue,
            motion,
            sequence: Arc::new(AtomicU64::new(1)),
            cancel,
        };
        for x in 0..10000 {
            commands.move_pointer(x, 10, 1);
        }
        assert!(commands.send(Command::Pointer {
            x: 10,
            y: 10,
            buttons: 0
        }));
        assert!(commands.send(Command::Key {
            key: 65,
            down: false
        }));
        assert!(!*cancel_rx.borrow());
        assert!(matches!(
            rx.recv().await,
            Some((_, Command::Pointer { buttons: 0, .. }))
        ));
        assert!(matches!(
            rx.recv().await,
            Some((_, Command::Key { down: false, .. }))
        ));
    }

    #[tokio::test]
    async fn the_stream_authenticates_shows_pixels_and_sends_input_only_in_control() {
        let (listener, origin) = listen().await;
        let bot = Uuid::new_v4();
        let server = tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_hdr_async(
                tcp,
                move |request: &Request, response: Response| {
                    assert_eq!(
                        request.uri().path(),
                        format!("/v1/bots/{bot}/desktop/stream")
                    );
                    assert_eq!(request.uri().query(), Some("mode=watch&cursor=native"));
                    assert_eq!(
                        request.headers()["authorization"],
                        format!("Bearer {}", "T".repeat(43))
                    );
                    Ok(response)
                },
            )
            .await
            .unwrap();
            ws.send(Message::Text(
                r#"{"type":"size","width":1,"height":1}"#.into(),
            ))
            .await
            .unwrap();
            ws.send(Message::Binary(png(1, 1, vec![40, 50, 60, 255]).into()))
                .await
                .unwrap();
            let mut received = Vec::new();
            loop {
                let text = ws.next().await.unwrap().unwrap().into_text().unwrap();
                if text.contains(r#""type":"mode""#) {
                    ws.send(Message::Text(text.clone())).await.unwrap();
                }
                received.push(text.to_string());
                if text.contains(r#""type":"release""#) {
                    return received;
                }
            }
        });
        let mut stream = open(client(origin), bot, false);
        assert!(matches!(
            stream.events.recv().await,
            Some(Event::Size {
                width: 1,
                height: 1
            })
        ));
        let Some(Event::Frame(frame)) = stream.events.recv().await else {
            panic!("expected desktop pixels");
        };
        assert_eq!(&*frame.pixels, &[40, 50, 60, 255]);
        // Watching: pointer and clipboard stay on this device.
        assert!(stream.commands.send(Command::Pointer {
            x: 0,
            y: 0,
            buttons: 1
        }));
        assert!(stream.commands.send(Command::Clipboard {
            text: "watching".into()
        }));
        assert!(stream.commands.send(Command::Mode {
            mode: DesktopMode::Control
        }));
        assert!(matches!(
            stream.events.recv().await,
            Some(Event::Mode(DesktopMode::Control))
        ));
        assert!(stream.commands.send(Command::Key {
            key: 65,
            down: true
        }));
        assert!(stream.commands.send(Command::Clipboard {
            text: "‘quoted’\n漢".into()
        }));
        assert!(stream.commands.send(Command::Release));
        assert_eq!(
            server.await.unwrap(),
            [
                r#"{"type":"mode","mode":"control"}"#,
                r#"{"type":"key","key":65,"down":true}"#,
                r#"{"type":"clipboard","text":"‘quoted’\n漢"}"#,
                r#"{"type":"release"}"#,
            ]
        );
    }

    #[tokio::test]
    async fn a_wake_is_asked_for_and_the_servers_failure_is_kept() {
        let (listener, origin) = listen().await;
        let server = tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_hdr_async(
                tcp,
                |request: &Request, response: Response| {
                    assert_eq!(
                        request.uri().query(),
                        Some("mode=watch&wake=true&cursor=native")
                    );
                    Ok(response)
                },
            )
            .await
            .unwrap();
            ws.send(Message::Text(
                r#"{"type":"error","code":"computer_unavailable","message":"The runtime is unavailable."}"#.into(),
            ))
            .await
            .unwrap();
            let _ = ws.close(None).await;
        });
        let mut stream = open(client(origin), Uuid::new_v4(), true);
        assert!(matches!(
            stream.events.recv().await,
            Some(Event::Error(message)) if message == "The runtime is unavailable."
        ));
        assert!(stream.events.recv().await.is_none());
        server.await.unwrap();
    }

    #[tokio::test]
    async fn a_refused_takeover_is_a_notice_and_a_stopped_computer_is_asleep() {
        let (listener, origin) = listen().await;
        let server = tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
            for text in [
                r#"{"type":"size","width":1,"height":1}"#,
                r#"{"type":"cursor","style":"text"}"#,
                r#"{"type":"error","code":"control_in_use","message":"Someone else has control."}"#,
                r#"{"type":"something_new"}"#,
                r#"{"type":"error","code":"computer_stopped","message":"Stopped."}"#,
            ] {
                ws.send(Message::Text(text.into())).await.unwrap();
            }
            let _ = tokio::time::timeout(Duration::from_secs(5), ws.next()).await;
        });
        let mut stream = open(client(origin), Uuid::new_v4(), false);
        assert!(matches!(
            stream.events.recv().await,
            Some(Event::Size { .. })
        ));
        assert!(matches!(
            stream.events.recv().await,
            Some(Event::Cursor("text"))
        ));
        assert!(matches!(
            stream.events.recv().await,
            Some(Event::Notice(message)) if message == "Someone else has control."
        ));
        assert!(matches!(stream.events.recv().await, Some(Event::Asleep)));
        assert!(stream.events.recv().await.is_none());
        drop(stream);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn a_burst_of_frames_ends_on_the_newest_without_going_back() {
        let (listener, origin) = listen().await;
        let server = tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
            ws.send(Message::Text(
                r#"{"type":"size","width":1,"height":1}"#.into(),
            ))
            .await
            .unwrap();
            for shade in 0..40 {
                ws.send(Message::Binary(png(1, 1, vec![shade, 0, 0, 255]).into()))
                    .await
                    .unwrap();
            }
            ws.send(Message::Text(r#"{"type":"mode","mode":"watch"}"#.into()))
                .await
                .unwrap();
            let _ = tokio::time::timeout(Duration::from_secs(5), ws.next()).await;
        });
        let mut stream = open(client(origin), Uuid::new_v4(), false);
        let mut shades = Vec::new();
        let mut mode = false;
        while !(mode && shades.last() == Some(&39)) {
            match stream.events.recv().await.unwrap() {
                Event::Frame(frame) => shades.push(frame.pixels[0]),
                Event::Mode(DesktopMode::Watch) => mode = true,
                _ => {}
            }
        }
        assert!(shades.is_sorted_by(|a, b| a < b), "{shades:?}");
        drop(stream);
        server.await.unwrap();
    }
}
