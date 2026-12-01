// SPDX-License-Identifier: MIT
// Node resolve hook for fresh-instance.ts: files under `root`, imported from a
// stamped parent, get a second URL carrying `mark`.
let mark = "";
let root = "";
let port;
export function initialize(data) { ({ mark, root, port } = data); }
export async function resolve(specifier, context, nextResolve) {
  const resolved = await nextResolve(specifier, context);
  if (context.parentURL?.includes(mark) && resolved.url.startsWith(root) && !resolved.url.includes(mark)) {
    const url = resolved.url + mark;
    if (port !== undefined && resolved.url.includes("/error-catalogs/")) port.postMessage(url);
    return { ...resolved, url, shortCircuit: true };
  }
  return resolved;
}
