// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! Runs the `sdk-call` fixture.
//!
//! `SDK_CALL_FIXTURE_BIND` is the address it serves (default `127.0.0.1:0`) and
//! `SDK_CALL_FIXTURE_ALT_BIND` the second address a scenario shows a client
//! that must see another server (default `127.0.0.1:0`). Once serving, it
//! prints `SDK_CALL_FIXTURE=http://<address>` on its first line of stdout; a
//! suite reads it from the environment variable of the same name.

use std::io::Write;

#[tokio::main]
async fn main() -> std::io::Result<()> {
    let bind = std::env::var("SDK_CALL_FIXTURE_BIND").unwrap_or_else(|_| "127.0.0.1:0".to_owned());
    let alt =
        std::env::var("SDK_CALL_FIXTURE_ALT_BIND").unwrap_or_else(|_| "127.0.0.1:0".to_owned());
    let bound = api_bones_sdk_call_fixture::Bound::bind(&bind, &alt).await?;
    println!("SDK_CALL_FIXTURE=http://{}", bound.addr()?);
    std::io::stdout().flush()?;
    bound.serve().await
}
