// SPDX-License-Identifier: MIT
//! What a client core takes from the machine it runs on: a file, an
//! environment variable, a unix socket and, on `wasm32`, a Postgres
//! connection.
//!
//! A native build asks the operating system itself. On `wasm32` the Node host
//! exchange answers through its `readText`, `readEnv`, `isSocket` and
//! `unixLine` members; a host without the exchange or the member, a browser
//! among them, answers `None`, `false` or [`UnixLineError::Unavailable`].
//! `sql_connect` asks its `sqlConnect`, `sqlQuery` and `sqlEnd` members; a
//! native build brings its own Postgres client.
//!
//! Every call asks again, and no value is logged or kept.

use std::time::Duration;

use zeroize::Zeroizing;

#[cfg(target_arch = "wasm32")]
mod sql;
#[cfg(target_arch = "wasm32")]
pub use sql::{SqlConn, SqlError, SqlOpts, SqlRows, sql_connect};

/// Why [`unix_line`] has no answer line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UnixLineError {
    /// No connection to the socket, with the cause.
    Connect(String),
    /// The connection failed, or the answer is not UTF-8, with the cause.
    Io(String),
    /// No answer line within the time allowed.
    Timeout,
    /// The answer line is longer than allowed.
    TooLong,
    /// The peer closed before it ended a line.
    Closed,
    /// The host has no unix sockets.
    Unavailable,
}

impl std::fmt::Display for UnixLineError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Connect(cause) => write!(formatter, "cannot connect: {cause}"),
            Self::Io(cause) => write!(formatter, "the exchange failed: {cause}"),
            Self::Timeout => formatter.write_str("no answer in time"),
            Self::TooLong => formatter.write_str("the answer is too long"),
            Self::Closed => formatter.write_str("closed without answering"),
            Self::Unavailable => formatter.write_str("this host has no unix sockets"),
        }
    }
}

impl std::error::Error for UnixLineError {}

/// The registry symbol of the Node host exchange.
#[cfg(all(target_arch = "wasm32", feature = "node-exchange"))]
pub(crate) const EXCHANGE_SLOT: &str = "brefwiz.api-bones.node-exchange";

/// The text of the file at `path`, or `None` when it is missing, unreadable or
/// the host has no files.
#[cfg(not(target_arch = "wasm32"))]
pub async fn read_text(path: &str) -> Option<Zeroizing<String>> {
    std::future::ready(std::fs::read_to_string(path).ok().map(Zeroizing::new)).await
}

/// The value of the environment variable `name`, or `None` when it is unset,
/// not Unicode or the host has no environment.
#[cfg(not(target_arch = "wasm32"))]
#[must_use]
pub fn env(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

/// Whether `path` is a unix socket; `false` when it cannot be told.
#[cfg(not(target_arch = "wasm32"))]
pub async fn is_socket(path: &str) -> bool {
    #[cfg(unix)]
    let found = {
        use std::os::unix::fs::FileTypeExt as _;
        std::fs::metadata(path).is_ok_and(|metadata| metadata.file_type().is_socket())
    };
    #[cfg(not(unix))]
    let found = {
        let _ = path;
        false
    };
    std::future::ready(found).await
}

/// Writes `line` as it is to the unix socket at `path` over a connection of its
/// own, and answers the text up to the first newline, the newline excluded.
///
/// Needs a Tokio runtime with I/O and time enabled.
///
/// # Errors
///
/// [`UnixLineError`] when no line of at most `max_line` bytes arrives `within`
/// the time allowed, or when the host has no unix sockets.
#[cfg(unix)]
pub async fn unix_line(
    path: &str,
    line: &[u8],
    max_line: usize,
    within: Duration,
) -> Result<Zeroizing<String>, UnixLineError> {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    let failed = |error: std::io::Error| UnixLineError::Io(error.to_string());
    let exchange = async {
        let mut stream = tokio::net::UnixStream::connect(path)
            .await
            .map_err(|error| UnixLineError::Connect(error.to_string()))?;
        stream.write_all(line).await.map_err(failed)?;
        let mut chunk = Zeroizing::new([0_u8; 4096]);
        let mut answer = Zeroizing::new(Vec::new());
        loop {
            let read = stream.read(&mut chunk[..]).await.map_err(failed)?;
            if read == 0 {
                return Err(UnixLineError::Closed);
            }
            let end = chunk[..read].iter().position(|byte| *byte == b'\n');
            answer.extend_from_slice(&chunk[..end.unwrap_or(read)]);
            if answer.len() > max_line {
                return Err(UnixLineError::TooLong);
            }
            if end.is_some() {
                break;
            }
        }
        std::str::from_utf8(&answer)
            .map(|text| Zeroizing::new(text.to_owned()))
            .map_err(|error| UnixLineError::Io(error.to_string()))
    };
    tokio::time::timeout(within, exchange)
        .await
        .map_err(|_| UnixLineError::Timeout)?
}

/// Answers [`UnixLineError::Unavailable`]: this target has no unix sockets.
///
/// # Errors
///
/// Always.
#[cfg(all(not(unix), not(target_arch = "wasm32")))]
pub async fn unix_line(
    _path: &str,
    _line: &[u8],
    _max_line: usize,
    _within: Duration,
) -> Result<Zeroizing<String>, UnixLineError> {
    std::future::ready(Err(UnixLineError::Unavailable)).await
}

/// The text of the file at `path`, or `None` when it is missing, unreadable or
/// the host has no files.
#[cfg(target_arch = "wasm32")]
pub async fn read_text(path: &str) -> Option<Zeroizing<String>> {
    // One thread: the wrapper keeps the future `Send` across the JS promise.
    send_wrapper::SendWrapper::new(async move {
        let outcome = ask("readText", &[path.into()])?;
        wasm_bindgen_futures::JsFuture::from(js_sys::Promise::resolve(&outcome))
            .await
            .ok()?
            .as_string()
            .map(Zeroizing::new)
    })
    .await
}

/// The value of the environment variable `name`, or `None` when it is unset,
/// not Unicode or the host has no environment.
#[cfg(target_arch = "wasm32")]
#[must_use]
pub fn env(name: &str) -> Option<String> {
    ask("readEnv", &[name.into()])?.as_string()
}

/// Whether `path` is a unix socket; `false` when it cannot be told.
#[cfg(target_arch = "wasm32")]
pub async fn is_socket(path: &str) -> bool {
    send_wrapper::SendWrapper::new(async move {
        let Some(outcome) = ask("isSocket", &[path.into()]) else {
            return false;
        };
        wasm_bindgen_futures::JsFuture::from(js_sys::Promise::resolve(&outcome))
            .await
            .ok()
            .and_then(|found| found.as_bool())
            .unwrap_or(false)
    })
    .await
}

/// Writes `line` as it is to the unix socket at `path` over a connection of its
/// own, and answers the text up to the first newline, the newline excluded.
///
/// # Errors
///
/// [`UnixLineError`] when no line of at most `max_line` bytes arrives `within`
/// the time allowed, or when the host has no unix sockets.
#[cfg(target_arch = "wasm32")]
pub async fn unix_line(
    path: &str,
    line: &[u8],
    max_line: usize,
    within: Duration,
) -> Result<Zeroizing<String>, UnixLineError> {
    send_wrapper::SendWrapper::new(async move {
        // Aborts the host's connection when dropped, the time running out included.
        let abort = crate::fetch::AbortOnDrop::new()
            .map_err(|error| UnixLineError::Io(error.to_string()))?;
        // A JS number; a bound beyond `u32` is no bound in practice.
        let limit = f64::from(u32::try_from(max_line).unwrap_or(u32::MAX));
        let arguments = [
            path.into(),
            js_sys::Uint8Array::from(line).into(),
            limit.into(),
            abort.controller.signal().into(),
        ];
        let outcome = ask("unixLine", &arguments).ok_or(UnixLineError::Unavailable)?;
        let answer = wasm_bindgen_futures::JsFuture::from(js_sys::Promise::resolve(&outcome));
        api_bones_rt::timeout(within, answer)
            .await
            .map_err(|_| UnixLineError::Timeout)?
            .map_err(|rejection| rejected(&rejection))?
            .as_string()
            .map(Zeroizing::new)
            .ok_or_else(|| UnixLineError::Io("the host answered no text".to_owned()))
    })
    .await
}

/// The error a rejection of `unixLine` states by its `code` and `message`.
#[cfg(target_arch = "wasm32")]
fn rejected(rejection: &wasm_bindgen::JsValue) -> UnixLineError {
    let member = |name: &str| {
        js_sys::Reflect::get(rejection, &name.into())
            .ok()
            .and_then(|value| value.as_string())
            .unwrap_or_default()
    };
    match member("code").as_str() {
        "CONNECT" => UnixLineError::Connect(member("message")),
        "TOO_LONG" => UnixLineError::TooLong,
        "CLOSED" => UnixLineError::Closed,
        _ => UnixLineError::Io(member("message")),
    }
}

/// A build without `node-exchange` names no exchange, so nothing answers.
#[cfg(all(target_arch = "wasm32", not(feature = "node-exchange")))]
fn ask(_member: &str, _arguments: &[wasm_bindgen::JsValue]) -> Option<wasm_bindgen::JsValue> {
    None
}

/// Calls the exchange's `member` with `arguments`.
#[cfg(all(target_arch = "wasm32", feature = "node-exchange"))]
fn ask(member: &str, arguments: &[wasm_bindgen::JsValue]) -> Option<wasm_bindgen::JsValue> {
    use wasm_bindgen::{JsCast as _, JsValue};

    let slot: JsValue = js_sys::Symbol::for_(EXCHANGE_SLOT).into();
    let exchange = js_sys::Reflect::get(&js_sys::global(), &slot)
        .ok()?
        .dyn_into::<js_sys::Function>()
        .ok()?;
    let function = js_sys::Reflect::get(&exchange, &JsValue::from_str(member))
        .ok()?
        .dyn_into::<js_sys::Function>()
        .ok()?;
    let arguments: js_sys::Array = arguments.iter().collect();
    js_sys::Reflect::apply(&function, &exchange, &arguments).ok()
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::{env, read_text};

    #[tokio::test]
    async fn a_file_is_read_as_text_and_what_cannot_be_read_is_none() {
        let directory = env!("CARGO_MANIFEST_DIR");
        let path = format!("{directory}/Cargo.toml");
        let expected = std::fs::read_to_string(&path).expect("the manifest");
        let read = read_text(&path).await.expect("a readable file");
        assert_eq!(*read, expected);
        assert!(
            read_text(&format!("{directory}/no-such-file"))
                .await
                .is_none()
        );
        assert!(read_text(directory).await.is_none());
    }

    #[test]
    fn an_environment_variable_is_read_and_an_unset_one_is_none() {
        assert_eq!(
            env("CARGO_MANIFEST_DIR"),
            std::env::var("CARGO_MANIFEST_DIR").ok()
        );
        assert!(env("API_BONES_TRANSPORT_UNSET_VARIABLE").is_none());
    }

    #[cfg(unix)]
    mod unix {
        use std::path::PathBuf;
        use std::time::Duration;

        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        use tokio::net::UnixListener;

        use super::super::{UnixLineError, is_socket, unix_line};

        const WITHIN: Duration = Duration::from_secs(5);

        /// A socket that reads one request, writes `answer`, then closes
        /// unless `hold` keeps the connection open.
        struct Peer(PathBuf);

        impl Peer {
            fn serving(name: &str, answer: &'static [u8], hold: bool) -> Self {
                let path = std::env::temp_dir().join(format!("abt-{}-{name}", std::process::id()));
                let _ = std::fs::remove_file(&path);
                let listener = UnixListener::bind(&path).expect("a socket");
                tokio::spawn(async move {
                    let (mut stream, _) = listener.accept().await.expect("a connection");
                    let mut request = [0_u8; 4];
                    stream.read_exact(&mut request).await.expect("the request");
                    assert_eq!(&request, b"ask\n");
                    stream.write_all(answer).await.expect("the answer");
                    if hold {
                        std::future::pending::<()>().await;
                    }
                });
                Self(path)
            }

            fn path(&self) -> &str {
                self.0.to_str().expect("a UTF-8 path")
            }

            async fn ask(&self, max_line: usize) -> Result<String, UnixLineError> {
                unix_line(self.path(), b"ask\n", max_line, WITHIN)
                    .await
                    .map(|line| line.to_string())
            }
        }

        impl Drop for Peer {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.0);
            }
        }

        #[tokio::test]
        async fn only_a_socket_is_a_socket() {
            let peer = Peer::serving("probe", b"", false);
            assert!(is_socket(peer.path()).await);
            let directory = env!("CARGO_MANIFEST_DIR");
            assert!(!is_socket(directory).await);
            assert!(!is_socket(&format!("{directory}/Cargo.toml")).await);
            assert!(!is_socket(&format!("{directory}/no-such-file")).await);
        }

        #[tokio::test]
        async fn the_first_line_is_the_answer_up_to_the_limit() {
            let peer = Peer::serving("line", b"four\nrest\n", true);
            assert_eq!(peer.ask(4).await.as_deref(), Ok("four"));
        }

        #[tokio::test]
        async fn a_longer_line_is_too_long() {
            let peer = Peer::serving("long", b"fives\n", true);
            assert_eq!(peer.ask(4).await, Err(UnixLineError::TooLong));
        }

        #[tokio::test]
        async fn a_peer_that_ends_no_line_has_closed() {
            let peer = Peer::serving("closed", b"half", false);
            assert_eq!(peer.ask(64).await, Err(UnixLineError::Closed));
        }

        #[tokio::test]
        async fn an_answer_that_is_not_utf8_is_an_io_error() {
            let peer = Peer::serving("bytes", b"\xff\n", true);
            assert!(matches!(peer.ask(64).await, Err(UnixLineError::Io(_))));
        }

        #[tokio::test]
        async fn a_silent_peer_times_out() {
            let peer = Peer::serving("silent", b"", true);
            let answer = unix_line(peer.path(), b"ask\n", 64, Duration::from_millis(50)).await;
            assert!(matches!(answer, Err(UnixLineError::Timeout)));
        }

        #[tokio::test]
        async fn a_missing_socket_cannot_be_connected() {
            let missing = format!("{}/no-such-socket", env!("CARGO_MANIFEST_DIR"));
            let answer = unix_line(&missing, b"ask\n", 64, WITHIN).await;
            assert!(matches!(answer, Err(UnixLineError::Connect(_))));
        }
    }
}
