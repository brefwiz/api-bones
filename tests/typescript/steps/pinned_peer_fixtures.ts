// SPDX-License-Identifier: MIT
/**
 * Real loopback TLS against a test CA, shared by the pinned-peer step lane and
 * the package's own tests. Nothing about the handshake is stubbed.
 */

import { execFileSync } from "node:child_process";
import { createPrivateKey, X509Certificate } from "node:crypto";
import dns from "node:dns";
import { readFileSync, writeFileSync } from "node:fs";
import { createSecureServer, type Http2SecureServer, type ServerHttp2Session } from "node:http2";
import type { AddressInfo, Socket } from "node:net";
import { join } from "node:path";

export interface Authority {
  cert: string;
  key: string;
}

export interface Leaf {
  cert: string;
  key: string;
}

let counter = 0;

function openssl(...args: string[]): void {
  execFileSync("openssl", args, { stdio: "ignore", timeout: 30_000 });
}

function newRequest(key: string, csr: string, commonName: string): void {
  openssl(
    "req", "-new", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1",
    "-nodes", "-keyout", key, "-out", csr, "-subj", `/CN=${commonName}`,
  );
}

export function authority(dir: string): Authority {
  const name = `ca${counter++}`;
  const key = join(dir, `${name}.key`);
  const cert = join(dir, `${name}.crt`);
  openssl(
    "req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1",
    "-nodes", "-keyout", key, "-out", cert, "-days", "1", "-subj", `/CN=test-ca-${name}`,
    "-addext", "basicConstraints=critical,CA:TRUE",
  );
  return { cert, key };
}

/**
 * A leaf issued by `ca` naming exactly `uris` as URI SANs (none when empty).
 * With `asCa` the leaf is itself a CA certificate: what an X509-SVID is not.
 */
export function leaf(
  dir: string,
  ca: Authority,
  uris: readonly string[],
  asCa = false,
  dnsNames: readonly string[] = [],
): Leaf {
  const name = `leaf${counter++}`;
  const key = join(dir, `${name}.key`);
  const csr = join(dir, `${name}.csr`);
  const cert = join(dir, `${name}.crt`);
  const ext = join(dir, `${name}.ext`);
  newRequest(key, csr, "leaf");
  const lines = [asCa ? "basicConstraints=CA:TRUE" : "basicConstraints=CA:FALSE"];
  // A CA leaf that also carries the server-auth usages passes OpenSSL's own
  // purpose check, so any refusal is the caller's.
  if (asCa) lines.push("keyUsage=digitalSignature,keyCertSign", "extendedKeyUsage=serverAuth");
  const names = [...uris.map((u) => `URI:${u}`), ...dnsNames.map((n) => `DNS:${n}`)];
  if (names.length > 0) lines.push(`subjectAltName=${names.join(",")}`);
  writeFileSync(ext, `${lines.join("\n")}\n`);
  openssl(
    "x509", "-req", "-in", csr, "-CA", ca.cert, "-CAkey", ca.key, "-CAcreateserial",
    "-out", cert, "-days", "1", "-extfile", ext,
  );
  return { cert: readFileSync(cert, "utf8"), key: readFileSync(key, "utf8") };
}

/**
 * A Workload API watcher holding `svid`, issued by `ca`, as this workload's
 * identity under `spiffeId`.
 */
export function watcherFor(spiffeId: string, svid: Leaf, ca: Authority) {
  return {
    current: () => ({
      spiffeId,
      leafDer: new X509Certificate(svid.cert).raw,
      intermediatesDer: [],
      privateKeyDer: createPrivateKey(svid.key).export({ type: "pkcs8", format: "der" }),
      bundleDer: new X509Certificate(readFileSync(ca.cert, "utf8")).raw,
    }),
  };
}

/** A self-signed certificate carrying no basicConstraints extension at all. */
export function bareCertificate(dir: string): string {
  const name = `bare${counter++}`;
  const key = join(dir, `${name}.key`);
  const csr = join(dir, `${name}.csr`);
  const cert = join(dir, `${name}.crt`);
  const ext = join(dir, `${name}.ext`);
  newRequest(key, csr, "bare");
  writeFileSync(ext, "keyUsage=keyCertSign\n");
  openssl("x509", "-req", "-in", csr, "-signkey", key, "-out", cert, "-days", "1", "-extfile", ext);
  return readFileSync(cert, "utf8");
}

export interface Listener {
  port: number;
  /** Whether any request so far arrived with a client certificate. */
  sawClientCert(): boolean;
  /** Handshakes the server completed. */
  handshakes(): number;
  close(): void;
}

/** A TLS server that asks for, but does not require, a client certificate. */
export async function listen(
  server: Leaf,
  tlsVersion?: "TLSv1.2" | "TLSv1.3",
): Promise<Listener> {
  let saw = false;
  let completed = 0;
  const https: Http2SecureServer = createSecureServer(
    {
      ...server,
      allowHTTP1: true,
      requestCert: true,
      rejectUnauthorized: false,
      ...(tlsVersion ? { minVersion: tlsVersion, maxVersion: tlsVersion } : {}),
    },
    (req, res) => {
      const presented = (
        req.socket as unknown as { getPeerCertificate(): object }
      ).getPeerCertificate();
      saw ||= Object.keys(presented).length > 0;
      // An empty message under the Connect unary protocol: the caller's RPC
      // completes only if the TLS handshake did.
      res.writeHead(200, { "content-type": "application/proto" });
      res.end();
    },
  );
  const sockets = new Set<Socket>();
  const sessions = new Set<ServerHttp2Session>();
  https.on("secureConnection", (socket) => {
    completed += 1;
    sockets.add(socket);
  });
  https.on("session", (session) => sessions.add(session));
  https.on("tlsClientError", () => {});
  await new Promise<void>((resolve) => https.listen(0, "127.0.0.1", resolve));
  return {
    port: (https.address() as AddressInfo).port,
    sawClientCert: () => saw,
    handshakes: () => completed,
    close: () => {
      https.close();
      for (const session of sessions) session.destroy();
      for (const socket of sockets) socket.destroy();
    },
  };
}

/**
 * Resolve `name` to loopback for this process, so a call to an in-fleet or
 * public host name reaches a real local listener. Returns the undo.
 */
export function resolveToLoopback(name: string): () => void {
  const system = dns.lookup;
  const loopback = (host: string, ...rest: unknown[]): void => {
    if (host !== name) {
      (system as unknown as (...args: unknown[]) => void)(host, ...rest);
      return;
    }
    const callback = rest[rest.length - 1] as (...args: unknown[]) => void;
    const all = (rest[0] as { all?: boolean }).all === true;
    process.nextTick(() =>
      all ? callback(null, [{ address: "127.0.0.1", family: 4 }]) : callback(null, "127.0.0.1", 4),
    );
  };
  dns.lookup = loopback as unknown as typeof dns.lookup;
  return () => {
    dns.lookup = system;
  };
}
