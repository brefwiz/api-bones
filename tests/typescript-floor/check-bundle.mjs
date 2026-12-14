// SPDX-License-Identifier: MIT
// Bundles the generated test-service wrapper with the runtime resolved from this
// package's node_modules, at the generator's floor version as
// install-runtime.mjs installed it. A name the wrapper imports that this
// runtime does not export fails the bundle with MISSING_EXPORT.

import { resolve } from "node:path";
import { fileURLToPath } from "node:url";

import { rolldown } from "rolldown";

const RUNTIME = "@brefwiz/api-bones-sdk-runtime";
const entry = resolve(
  fileURLToPath(new URL(".", import.meta.url)),
  "../../api-bones-test-service-sdk-ts/src/generated/index.ts",
);
const isRuntime = (id) => id === RUNTIME || id.startsWith(`${RUNTIME}/`);
const bare = (id) => !id.startsWith(".") && !id.startsWith("/") && !/^[A-Za-z]:/.test(id) && !id.startsWith("\0");

try {
  const build = await rolldown({
    input: entry,
    platform: "browser",
    logLevel: "silent",
    plugins: [
      {
        name: "runtime-at-the-floor",
        resolveId: (id) => (isRuntime(id) ? fileURLToPath(import.meta.resolve(id)) : null),
      },
    ],
    external: (id) => !isRuntime(id) && bare(id),
    onLog: (_level, log) => {
      if (log.code === "MISSING_EXPORT") {
        throw new Error(log.message);
      }
    },
  });
  const { output } = await build.generate({ format: "esm" });
  const twice = output
    .flatMap((chunk) => (chunk.type === "chunk" ? chunk.moduleIds : []))
    .filter((id) => /generated[\\/]proto[\\/]bones[\\/]v1[\\/](annotations|errors|pagination)_pb/.test(id));
  if (twice.length > 0) {
    throw new Error(`bones/v1 bundled from the wrapper, not the runtime: ${twice.join(", ")}`);
  }
} catch (error) {
  console.error(`the wrapper does not bundle against ${RUNTIME} at the floor version:`);
  console.error(error instanceof Error ? error.message : error);
  process.exit(1);
}
