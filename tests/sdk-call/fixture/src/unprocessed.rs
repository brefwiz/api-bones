// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! A connection that refuses its first stream as unprocessed: the HTTP/2
//! frames of a server that takes the stream and resets it with
//! `REFUSED_STREAM`, which RFC 9113 section 8.7 defines as not processed.

use std::io;
use std::sync::Arc;

use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;

use crate::scenario::Scenario;

/// What every HTTP/2 connection of a client that knows the server speaks it
/// opens with.
const PREFACE: &[u8; 24] = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n";

const HEADERS: u8 = 1;
const RST_STREAM: u8 = 3;
const SETTINGS: u8 = 4;
const PING: u8 = 6;
const ACK: u8 = 1;
const REFUSED_STREAM: u32 = 7;

/// Whether the connection opens as an HTTP/2 one, without consuming a byte.
pub(crate) async fn is_http2(stream: &TcpStream) -> bool {
    let mut start = [0; 3];
    loop {
        match stream.peek(&mut start).await {
            Ok(0) | Err(_) => return false,
            Ok(read) if start[..read] != PREFACE[..read] => return false,
            Ok(read) if read == start.len() => return true,
            Ok(_) => tokio::task::yield_now().await,
        }
    }
}

/// Serves `stream` until its client leaves, resetting every stream it opens
/// and counting each in `scenario`.
pub(crate) async fn refuse(mut stream: TcpStream, scenario: Arc<Scenario>) -> io::Result<()> {
    let mut preface = [0; PREFACE.len()];
    stream.read_exact(&mut preface).await?;
    write(&mut stream, SETTINGS, 0, 0, &[]).await?;
    loop {
        let mut head = [0; 9];
        stream.read_exact(&mut head).await?;
        let length = u32::from_be_bytes([0, head[0], head[1], head[2]]);
        let (kind, flags) = (head[3], head[4]);
        let id = u32::from_be_bytes([head[5], head[6], head[7], head[8]]) & 0x7fff_ffff;
        let mut payload = vec![0; length as usize];
        stream.read_exact(&mut payload).await?;
        match kind {
            SETTINGS if flags & ACK == 0 => write(&mut stream, SETTINGS, ACK, 0, &[]).await?,
            PING if flags & ACK == 0 => write(&mut stream, PING, ACK, 0, &payload).await?,
            HEADERS => {
                scenario.with(|state| state.unprocessed += 1);
                write(
                    &mut stream,
                    RST_STREAM,
                    0,
                    id,
                    &REFUSED_STREAM.to_be_bytes(),
                )
                .await?;
            }
            _ => {}
        }
    }
}

/// Writes one frame.
async fn write(
    stream: &mut TcpStream,
    kind: u8,
    flags: u8,
    id: u32,
    payload: &[u8],
) -> io::Result<()> {
    let length = u32::try_from(payload.len()).map_err(io::Error::other)?;
    let mut frame = length.to_be_bytes()[1..].to_vec();
    frame.extend([kind, flags]);
    frame.extend(id.to_be_bytes());
    frame.extend(payload);
    stream.write_all(&frame).await
}
