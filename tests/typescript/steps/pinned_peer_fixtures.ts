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
 * A CA issued by `ca`, naming `uri` as its URI SAN when one is given: an
 * authority between a leaf and the root.
 */
export function intermediate(dir: string, ca: Authority, uri?: string, holding?: Authority): Authority {
  const lines = ["basicConstraints=critical,CA:TRUE", "keyUsage=critical,keyCertSign"];
  if (uri !== undefined) lines.push(`subjectAltName=URI:${uri}`);
  return constrained(dir, ca, lines, holding);
}

/** A certificate for `csr` signed by `ca`, valid between two instants. */
function signBetween(
  dir: string,
  ca: Authority,
  csr: string,
  ext: string,
  [from, to]: readonly [string, string],
): string {
  const name = `dated${counter++}`;
  const config = join(dir, `${name}.cnf`);
  const database = join(dir, `${name}.db`);
  const cert = join(dir, `${name}.crt`);
  writeFileSync(database, "");
  writeFileSync(
    config,
    [
      "[ca]", "default_ca=dated",
      "[dated]", `database=${database}`, `new_certs_dir=${dir}`, "rand_serial=yes",
      "default_md=sha256", "policy=any",
      "[any]", "commonName=supplied", "",
    ].join("\n"),
  );
  openssl(
    "ca", "-batch", "-notext", "-config", config, ...(ca.cert === "" ? ["-selfsign"] : ["-cert", ca.cert]), "-keyfile", ca.key,
    "-in", csr, "-out", cert, "-startdate", from, "-enddate", to, "-extfile", ext,
  );
  return readFileSync(cert, "utf8");
}

/** A self-signed CA whose validity ended in 2001. */
export function expiredAuthority(dir: string): Authority {
  const name = `old${counter++}`;
  const key = join(dir, `${name}.key`);
  const csr = join(dir, `${name}.csr`);
  const cert = join(dir, `${name}.crt`);
  const ext = join(dir, `${name}.ext`);
  newRequest(key, csr, `test-ca-${name}`);
  writeFileSync(ext, "basicConstraints=critical,CA:TRUE\n");
  writeFileSync(cert, signBetween(dir, { cert: "", key }, csr, ext, ["20000101000000Z", "20010101000000Z"]));
  return { cert, key };
}

/** `pem` with the last bit of its signature flipped. */
function forged(pem: string): string {
  const der = Buffer.from(new X509Certificate(pem).raw);
  der.writeUInt8(der.readUInt8(der.length - 1) ^ 1, der.length - 1);
  return `-----BEGIN CERTIFICATE-----\n${der.toString("base64").match(/.{1,64}/g)!.join("\n")}\n-----END CERTIFICATE-----\n`;
}

/**
 * An authority under `ca` carrying exactly the extension lines given; with
 * `holding`, another certificate of that one's subject name and key.
 */
function constrained(dir: string, ca: Authority, extensions: readonly string[], holding?: Authority): Authority {
  const name = `int${counter++}`;
  const key = holding?.key ?? join(dir, `${name}.key`);
  const csr = join(dir, `${name}.csr`);
  const cert = join(dir, `${name}.crt`);
  const ext = join(dir, `${name}.ext`);
  if (holding === undefined) newRequest(key, csr, `intermediate-${name}`);
  else {
    const { subject } = new X509Certificate(readFileSync(holding.cert, "utf8"));
    openssl("req", "-new", "-key", key, "-out", csr, "-subj", `/${subject}`);
  }
  writeFileSync(ext, `${extensions.join("\n")}\n`);
  openssl(
    "x509", "-req", "-in", csr, "-CA", ca.cert, "-CAkey", ca.key, "-CAcreateserial",
    "-out", cert, "-days", "1", "-extfile", ext,
  );
  return { cert, key };
}

/** The authorities between `root` and a leaf whose chain has `fault`, root side first. */
function faultyPath(dir: string, root: Authority, fault: string): Authority[] {
  const signs = "keyUsage=critical,keyCertSign";
  const isCa = "basicConstraints=critical,CA:TRUE";
  switch (fault) {
    case "exceeds a path length": {
      const limited = constrained(dir, root, [`${isCa},pathlen:0`, signs]);
      return [limited, constrained(dir, limited, [isCa, signs])];
    }
    case "is outside a name constraint":
      return [
        constrained(dir, root, [isCa, signs, "nameConstraints=critical,permitted;DNS:example.invalid"]),
      ];
    case "is issued by a certificate that is no CA":
      return [constrained(dir, root, ["basicConstraints=critical,CA:FALSE"])];
    case "is issued by a CA lacking keyCertSign":
      return [constrained(dir, root, [isCa, "keyUsage=critical,digitalSignature"])];
    default:
      return [];
  }
}

/** A server certificate for `host` whose chain to `root` has exactly `fault`, with what is served after it. */
export function faultyHostLeaf(dir: string, root: Authority, fault: string, host: string): Leaf {
  const path = faultyPath(dir, root, fault);
  const issuer = path.at(-1) ?? root;
  const name = `faulty${counter++}`;
  const key = join(dir, `${name}.key`);
  const csr = join(dir, `${name}.csr`);
  const cert = join(dir, `${name}.crt`);
  const ext = join(dir, `${name}.ext`);
  newRequest(key, csr, "leaf");
  const usages: Record<string, string> = {
    "is not for server authentication": "clientAuth",
    "carries only the Microsoft SGC usage": "msSGC",
  };
  const usage = usages[fault] ?? "serverAuth";
  const constraints =
    fault === "is itself a CA"
      ? "basicConstraints=CA:TRUE\nkeyUsage=digitalSignature,keyCertSign"
      : fault === "lacks the digitalSignature key usage"
        ? "basicConstraints=CA:FALSE\nkeyUsage=keyEncipherment"
        : "basicConstraints=CA:FALSE";
  writeFileSync(ext, `${constraints}\nextendedKeyUsage=${usage}\nsubjectAltName=DNS:${host}\n`);
  const signed = (): string => {
    openssl(
      "x509", "-req", "-in", csr, "-CA", issuer.cert, "-CAkey", issuer.key, "-CAcreateserial",
      "-out", cert, "-days", "1", "-extfile", ext,
    );
    return readFileSync(cert, "utf8");
  };
  const faults: Record<string, () => string> = {
    "has expired": () => signBetween(dir, issuer, csr, ext, ["20000101000000Z", "20010101000000Z"]),
    "is not yet valid": () =>
      signBetween(dir, issuer, csr, ext, ["30000101000000Z", "30010101000000Z"]),
    "has a forged signature": () => forged(signed()),
    "is self-signed": () => {
      openssl("x509", "-req", "-in", csr, "-signkey", key, "-out", cert, "-days", "1", "-extfile", ext);
      return readFileSync(cert, "utf8");
    },
    "is not for server authentication": signed,
    "is itself a CA": signed,
    "exceeds a path length": signed,
    "is outside a name constraint": signed,
    "is issued by a certificate that is no CA": signed,
    "lacks the digitalSignature key usage": signed,
    "is issued by a CA lacking keyCertSign": signed,
    "carries only the Microsoft SGC usage": signed,
  };
  const make = faults[fault];
  if (make === undefined) throw new Error(`no fixture for a certificate that ${fault}`);
  const chain = path.map((ca) => readFileSync(ca.cert, "utf8")).reverse().join("");
  return { cert: make() + chain, key: readFileSync(key, "utf8") };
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
 * Resolve `name` to a local IPv4 `address`, loopback by default, for this
 * process, so a call to an in-fleet or public host name reaches a real local
 * listener. Returns the undo.
 */
export function resolveToLoopback(name: string, address = "127.0.0.1"): () => void {
  const system = dns.lookup;
  const loopback = (host: string, ...rest: unknown[]): void => {
    if (host !== name) {
      (system as unknown as (...args: unknown[]) => void)(host, ...rest);
      return;
    }
    const callback = rest[rest.length - 1] as (...args: unknown[]) => void;
    const all = (rest[0] as { all?: boolean }).all === true;
    process.nextTick(() =>
      all ? callback(null, [{ address, family: 4 }]) : callback(null, address, 4),
    );
  };
  dns.lookup = loopback as unknown as typeof dns.lookup;
  return () => {
    dns.lookup = system;
  };
}
