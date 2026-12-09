// SPDX-License-Identifier: MIT
//! A Postgres connection through the Node host exchange.
//!
//! Values cross as Postgres text both ways: bind every parameter as text or
//! `NULL` and cast it in the statement (`$1::uuid`), and project every column
//! as `::text`.

use std::time::Duration;

use js_sys::{Array, Object, Promise, Reflect};
use send_wrapper::SendWrapper;
use wasm_bindgen::{JsCast as _, JsValue};
use wasm_bindgen_futures::JsFuture;

use super::ask;

/// How [`sql_connect`] opens a connection.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SqlOpts {
    /// The `application_name` the server reports.
    pub application_name: Option<String>,
    /// How long the connection may take to open; unbounded when `None`.
    pub connect_timeout: Option<Duration>,
    /// Names the connection when the host reports that it was lost.
    pub label: String,
}

/// What a statement answered.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SqlRows {
    /// The column names, in order.
    pub columns: Vec<String>,
    /// The cells of each row, as Postgres text; `None` is `NULL`.
    pub rows: Vec<Vec<Option<String>>>,
    /// The rows the statement affected, when the server counts them.
    pub affected: Option<u64>,
}

/// Why a connection or a statement failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SqlError {
    /// The server refused.
    Server {
        /// The SQLSTATE of the refusal.
        sqlstate: String,
        /// The server's message.
        message: String,
    },
    /// No connection to the server, with the cause.
    Connect(String),
    /// The connection is gone, with the cause.
    Closed(String),
    /// No answer within the time allowed; the connection is closed.
    Timeout,
    /// The exchange failed, with the cause.
    Io(String),
    /// The host has no Postgres client.
    Unavailable,
}

impl std::fmt::Display for SqlError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Server { sqlstate, message } => write!(formatter, "{message} ({sqlstate})"),
            Self::Connect(cause) => write!(formatter, "cannot connect: {cause}"),
            Self::Closed(cause) => write!(formatter, "the connection is closed: {cause}"),
            Self::Timeout => formatter.write_str("no answer in time"),
            Self::Io(cause) => write!(formatter, "the exchange failed: {cause}"),
            Self::Unavailable => formatter.write_str("this host has no Postgres client"),
        }
    }
}

impl std::error::Error for SqlError {}

/// One open connection: session state such as an advisory lock or an open
/// transaction holds across its statements.
#[derive(Debug)]
pub struct SqlConn(SendWrapper<JsValue>);

/// Opens a connection to the Postgres server at `url`.
///
/// # Errors
///
/// [`SqlError`] when the server cannot be reached or refuses, and
/// [`SqlError::Unavailable`] on a host without a Postgres client.
pub async fn sql_connect(url: &str, opts: &SqlOpts) -> Result<SqlConn, SqlError> {
    // One thread: the wrapper keeps the future `Send` across the JS promise.
    SendWrapper::new(async move {
        let options = Object::new();
        let millis = opts.connect_timeout.map_or(JsValue::NULL, |within| {
            JsValue::from_f64(within.as_secs_f64() * 1000.0)
        });
        let name = opts
            .application_name
            .as_deref()
            .map_or(JsValue::NULL, JsValue::from_str);
        for (member, value) in [
            ("applicationName", name),
            ("connectTimeoutMs", millis),
            ("label", JsValue::from_str(&opts.label)),
        ] {
            Reflect::set(&options, &member.into(), &value)
                .map_err(|_| SqlError::Io("the options cannot be built".to_owned()))?;
        }
        let outcome =
            ask("sqlConnect", &[url.into(), options.into()]).ok_or(SqlError::Unavailable)?;
        JsFuture::from(Promise::resolve(&outcome))
            .await
            .map(|connection| SqlConn(SendWrapper::new(connection)))
            .map_err(|rejection| rejected(&rejection))
    })
    .await
}

impl SqlConn {
    /// Runs one statement.
    ///
    /// # Errors
    ///
    /// [`SqlError`] when the statement is refused or has no answer `within`
    /// the time allowed.
    pub async fn query(
        &self,
        sql: &str,
        params: &[Option<&str>],
        within: Duration,
    ) -> Result<SqlRows, SqlError> {
        SendWrapper::new(async move {
            // Aborts the host's call when dropped, the time running out included.
            let abort = crate::fetch::AbortOnDrop::new()
                .map_err(|error| SqlError::Io(error.to_string()))?;
            let params: Array = params
                .iter()
                .map(|param| param.map_or(JsValue::NULL, JsValue::from_str))
                .collect();
            let arguments = [
                (*self.0).clone(),
                sql.into(),
                params.into(),
                abort.controller.signal().into(),
            ];
            let outcome = ask("sqlQuery", &arguments).ok_or(SqlError::Unavailable)?;
            let answer = api_bones_rt::timeout(within, JsFuture::from(Promise::resolve(&outcome)))
                .await
                .map_err(|_| SqlError::Timeout)?
                .map_err(|rejection| rejected(&rejection))?;
            rows_of(&answer).ok_or_else(|| SqlError::Io("the host answered no rows".to_owned()))
        })
        .await
    }

    /// Ends the connection and answers why it was lost, when it was.
    pub async fn end(self) -> Option<String> {
        SendWrapper::new(async move {
            let outcome = ask("sqlEnd", &[(*self.0).clone()])?;
            JsFuture::from(Promise::resolve(&outcome))
                .await
                .ok()?
                .as_string()
        })
        .await
    }
}

fn member(of: &JsValue, name: &str) -> Option<JsValue> {
    Reflect::get(of, &name.into()).ok()
}

/// A JS string or `null`; anything else is no cell.
fn cell(value: &JsValue) -> Option<Option<String>> {
    if value.is_null() {
        Some(None)
    } else {
        value.as_string().map(Some)
    }
}

fn rows_of(answer: &JsValue) -> Option<SqlRows> {
    let array = |value: JsValue| value.dyn_into::<Array>().ok();
    let columns = array(member(answer, "columns")?)?
        .iter()
        .map(|name| name.as_string())
        .collect::<Option<_>>()?;
    let rows = array(member(answer, "rows")?)?
        .iter()
        .map(|row| -> Option<Vec<Option<String>>> {
            array(row)?.iter().map(|value| cell(&value)).collect()
        })
        .collect::<Option<_>>()?;
    // A row count is a whole JS number, which prints as one.
    let affected = member(answer, "affected")?
        .as_f64()
        .and_then(|count| count.to_string().parse().ok());
    Some(SqlRows {
        columns,
        rows,
        affected,
    })
}

/// The error a rejection states by its `code` and `message`.
fn rejected(rejection: &JsValue) -> SqlError {
    let text = |name: &str| {
        member(rejection, name)
            .and_then(|value| value.as_string())
            .unwrap_or_default()
    };
    let (code, message) = (text("code"), text("message"));
    match code.as_str() {
        "CONNECT" => SqlError::Connect(message),
        "CLOSED" | "ABORTED" => SqlError::Closed(message),
        "UNAVAILABLE" => SqlError::Unavailable,
        // An SQLSTATE is five characters; no word above is.
        state if state.len() == 5 => SqlError::Server {
            sqlstate: code,
            message,
        },
        _ => SqlError::Io(message),
    }
}
