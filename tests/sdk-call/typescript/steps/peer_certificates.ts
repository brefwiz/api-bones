// SPDX-License-Identifier: MIT
/** Certificate authorities and leaves a scenario issues for the TLS peers it serves. */

import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

/** A certificate and its key, as PEM text. */
export interface Issued {
  certPem: string;
  keyPem: string;
}

/** A certificate authority of one scenario, and the directory that holds its files. */
export interface Authority extends Issued {
  directory: string;
}

/** Runs `openssl req -x509` in `directory` with a fresh P-256 key, and reads what it made. */
function certificate(directory: string, file: string, commonName: string, extensions: string[], signer: string[]): Issued {
  execFileSync(
    "openssl",
    [
      "req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1", "-nodes", "-days", "2",
      "-keyout", `${file}.key`, "-out", `${file}.pem`, "-subj", `/CN=${commonName}`,
      ...signer,
      ...extensions.flatMap((extension) => ["-addext", extension]),
    ],
    { cwd: directory, stdio: "pipe" },
  );
  const read = (name: string): string => readFileSync(join(directory, name), "utf8");
  return { certPem: read(`${file}.pem`), keyPem: read(`${file}.key`) };
}

export function newAuthority(name: string): Authority {
  const directory = mkdtempSync(join(tmpdir(), "abx-peers-"));
  const issued = certificate(directory, "ca", name, ["keyUsage=critical,keyCertSign"], []);
  return { ...issued, directory };
}

/** A leaf of `authority` for `usage`, carrying `names` as its subject alternative names. */
export function leaf(authority: Authority, commonName: string, usage: "clientAuth" | "serverAuth", names: string[]): Issued {
  const extensions = ["basicConstraints=critical,CA:FALSE", "keyUsage=critical,digitalSignature", `extendedKeyUsage=${usage}`];
  if (names.length > 0) extensions.push(`subjectAltName=${names.join(",")}`);
  return certificate(authority.directory, commonName, commonName, extensions, ["-CA", "ca.pem", "-CAkey", "ca.key"]);
}

/** A CA `authority` issued, carrying `names` as its subject alternative names, in a directory of its own. */
export function intermediate(authority: Authority, name: string, names: string[]): Authority {
  const directory = mkdtempSync(join(tmpdir(), "abx-peers-"));
  const signer = ["-CA", join(authority.directory, "ca.pem"), "-CAkey", join(authority.directory, "ca.key")];
  const extensions = ["keyUsage=critical,keyCertSign", "subjectAltName=" + names.join(",")];
  return { ...certificate(directory, "ca", name, extensions, signer), directory };
}
