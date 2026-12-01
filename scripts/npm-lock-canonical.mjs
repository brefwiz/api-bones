// SPDX-License-Identifier: MIT
// node scripts/npm-lock-canonical.mjs <package-lock.json> <registry>
//
// Rewrites every resolved URL under <registry>, the one the lock was recorded
// from (a mirror), to the public registry, in place, so a recorded lockfile
// names hosts any machine can reach. Nothing else changes. Exits 1, leaving the file as it was, when a
// rewritten entry has no integrity or a resolved URL names any other host than
// the public registry or the declared registry of its scope.
import fs from "node:fs";

const PUBLIC = "https://registry.npmjs.org/";
const SCOPED_HOSTS = { "@brefwiz": "git.brefwiz.com" };

const [lockPath, configured, ...extra] = process.argv.slice(2);
if (configured === undefined || extra.length > 0) {
  console.error("usage: npm-lock-canonical.mjs <package-lock.json> <registry the lock was recorded from>");
  process.exit(2);
}

if (!/^https?:\/\/\S+$/.test(configured)) {
  console.error(`npm-lock-canonical: the recording registry is no URL: ${JSON.stringify(configured)}`);
  process.exit(1);
}
const registry = `${configured.replace(/\/+$/, "")}/`;

const lock = JSON.parse(fs.readFileSync(lockPath, "utf8"));
const refused = [];
let rewritten = 0;
for (const [key, entry] of Object.entries(lock.packages)) {
  const { resolved } = entry;
  if (resolved === undefined || entry.link || resolved.startsWith("file:")) continue;
  if (registry !== PUBLIC && resolved.startsWith(registry)) {
    entry.resolved = PUBLIC + resolved.slice(registry.length);
    rewritten += 1;
    if (!entry.integrity) refused.push(`${key}: rewritten from the mirror but has no integrity`);
  }
  const host = URL.canParse(entry.resolved) ? new URL(entry.resolved).host : undefined;
  const name = entry.name ?? key.split("node_modules/").at(-1);
  if (host !== new URL(PUBLIC).host && (host === undefined || host !== SCOPED_HOSTS[name.split("/")[0]])) {
    refused.push(`${key}: resolved names a host no other machine is promised to reach: ${entry.resolved}`);
  }
}
if (refused.length > 0) {
  console.error(`npm-lock-canonical: ${lockPath} (recording registry ${registry}):`);
  for (const line of refused) console.error(`  ${line}`);
  process.exit(1);
}
fs.writeFileSync(lockPath, `${JSON.stringify(lock, null, 2)}\n`);
console.log(`npm-lock-canonical: ${rewritten} resolved URL(s) of ${lockPath} moved from ${registry} to ${PUBLIC}`);
