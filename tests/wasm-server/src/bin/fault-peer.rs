// SPDX-License-Identifier: MIT
//! `fault-peer`: one [`FaultPeer`] per way of failing, for a caller in another
//! process. The certificates are minted at start-up.
//!
//! Its one argument is the IP address every peer listens on and the server
//! leaf names.
//!
//! On stdout, in order: the PEM blocks `ca_pem`, `caller_cert_pem` and
//! `caller_key_pem`, each as `<name>` on its own line followed by the block;
//! `caller_not_after <seconds since the epoch>`; one `port <fault> <port>` line
//! per peer; `ready`. Then one `read <fault>` line per request a peer has read
//! to its end. It serves until it is stopped.

use std::io::{self, Write};
use std::net::IpAddr;
use std::process::ExitCode;

use api_bones_wasm_test_server::fault::{Fault, FaultPeer, Pki};
use tokio::task::JoinSet;

const FAULTS: [(&str, Fault); 10] = [
    ("reset", Fault::ResetConnection { answered: 0 }),
    ("reset-second", Fault::ResetConnection { answered: 1 }),
    ("refuse-tls12", Fault::RefuseCertificateTls12),
    ("refuse-tls13", Fault::RefuseCertificateTls13),
    ("reset-after-item", Fault::ResetStreamAfterItem),
    ("reset-after-head", Fault::ResetStreamAfterHead),
    ("deny", Fault::Deny),
    ("gateway-timeout", Fault::GatewayTimeout),
    ("hang", Fault::Hang),
    ("misnamed", Fault::MisnamedCertificate),
];

fn say(line: &str) -> io::Result<()> {
    let mut out = io::stdout().lock();
    writeln!(out, "{line}")?;
    out.flush()
}

async fn serve() -> io::Result<()> {
    let address: IpAddr = std::env::args()
        .nth(1)
        .ok_or_else(|| io::Error::other("usage: fault-peer <ip-address>"))?
        .parse()
        .map_err(io::Error::other)?;
    let pki = Pki::mint(address)?;
    for (name, pem) in [
        ("ca_pem", &pki.ca_pem),
        ("stranger_pem", &pki.stranger_pem),
        ("caller_cert_pem", &pki.caller.cert_pem),
        ("caller_key_pem", &pki.caller.key_pem),
    ] {
        say(name)?;
        say(pem.trim_end())?;
    }
    say(&format!("caller_not_after {}", pki.caller_not_after))?;
    let mut peers = JoinSet::new();
    for (name, fault) in FAULTS {
        let mut peer = FaultPeer::start(&pki, address, fault).await?;
        say(&format!("port {name} {}", peer.addr.port()))?;
        peers.spawn(async move {
            while peer.request_read().await {
                say(&format!("read {name}"))?;
            }
            Ok::<_, io::Error>(())
        });
    }
    say("ready")?;
    while let Some(ended) = peers.join_next().await {
        ended.map_err(io::Error::other)??;
    }
    Ok(())
}

#[tokio::main]
async fn main() -> ExitCode {
    match serve().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("fault-peer: {error}");
            ExitCode::FAILURE
        }
    }
}
