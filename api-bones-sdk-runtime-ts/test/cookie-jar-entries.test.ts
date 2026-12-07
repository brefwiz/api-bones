// SPDX-License-Identifier: MIT
// Importing the node entry installs a process-wide cookie jar, so these imports
// live apart from the tests of the browser entry.
import { describe, expect, it } from "vitest";

describe("every entry", () => {
  it("exports the cookie jar and the backend-for-frontend session", async () => {
    for (const entry of [await import("../src/index.js"), await import("../src/browser.js"), await import("../src/node.js")]) {
      expect(entry.cookieJar).toBeTypeOf("function");
      expect(entry.browserBffSession).toBeTypeOf("function");
    }
  });
});
