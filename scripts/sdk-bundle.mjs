// SPDX-License-Identifier: MIT
// The one bundling of the sdk-call checks: what a browser application that
// imports `exported` from the module at `entry` would ship. Used by
// sdk-bundle-probe.mjs alone: its check of the whole SDK and its `--bundle`
// mode, which the TypeScript steps of the sdk-call lane run, bundle with the
// same settings.

/**
 * @param {{ build: (options: object) => Promise<{ outputFiles: { text: string }[] }> }} esbuild the bundler
 * @param {string} entry the module the exports come from
 * @param {string} resolveDir where the bundled modules resolve their imports from
 * @param {string} exported the export clause, such as `{ LobbyClient }` or `*`
 * @returns {Promise<string>} the text of the bundle
 */
export async function bundleOf(esbuild, entry, resolveDir, exported) {
  const result = await esbuild.build({
    stdin: { contents: `export ${exported} from ${JSON.stringify(entry)};`, resolveDir },
    bundle: true,
    format: "esm",
    platform: "browser",
    target: "es2022",
    packages: "external",
    write: false,
  });
  return result.outputFiles[0].text;
}
