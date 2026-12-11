// SPDX-License-Identifier: MIT
export function bundleOf(
  esbuild: { build(options: object): Promise<{ outputFiles: { text: string }[] }> },
  entry: string,
  resolveDir: string,
  exported: string,
): Promise<string>;
