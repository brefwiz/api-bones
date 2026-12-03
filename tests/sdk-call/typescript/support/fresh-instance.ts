// SPDX-License-Identifier: MIT
/**
 * A second module instance of the generated package, for the lanes that judge
 * what one instance holds apart from another. A Node resolve hook gives every
 * file of the package's `dist`, when imported from the instance's entry, a
 * second URL carrying `mark`, so the glue module and its wasm instance load
 * again beside the others. With a `port`, each stamped URL under
 * `error-catalogs/` is posted to it.
 */

import { register } from "node:module";
import type { MessagePort } from "node:worker_threads";

/** Imports the package entry as a fresh instance stamped with `query`; `port` receives the catalog chunk URLs it resolves. */
export async function importFreshInstance<T>(query: string, port?: MessagePort): Promise<T> {
  const target = import.meta.resolve("@brefwiz/api-bones-test-service-sdk");
  const stamp = `?${query}`;
  register("./stamp-hook.mjs", {
    parentURL: import.meta.url,
    data: { mark: stamp, root: new URL("../", target).href, port },
    transferList: port === undefined ? [] : [port],
  });
  return (await import(`${target}${stamp}`)) as T;
}
