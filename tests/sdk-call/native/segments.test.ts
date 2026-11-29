// SPDX-License-Identifier: MIT
// Runs the golden segment expander of the generated host kit. sdk-call-run-typescript
// copies this file beside the generated suite.
import assert, { AssertionError } from "node:assert/strict";
import { test } from "node:test";

import { Segments } from "./HostKit.ts";

const golden = (bounds: string): string => `{"items":[{"seq":${bounds}}]}`;

test("segments expand to integers typed as their bounds", () => {
  assert.deepEqual(Segments.read(golden("[-1,1]")), { items: [-1, 0, 1] });
  assert.deepEqual(Segments.read(golden('["9","10"]')), { items: ["9", "10"] });
  assert.deepEqual(Segments.read('{"ratio":1.5,"text":"1.0","items":[2e0]}'), { ratio: 1.5, text: "1.0", items: [2] });
});

test("a malformed segment is refused", () => {
  for (const bounds of [
    "[2,1]",
    "[1,1000001]",
    '[1,"2"]',
    "[1]",
    "3",
    '["01","2"]',
    '["-0","2"]',
    '["1.0","2"]',
    '["1e2","200"]',
    '["9223372036854775808","9223372036854775808"]',
    "[1.0,2]",
    "[1e0,2]",
    "[1,1e2]",
    "[-0,2]",
    "[1.5,2]",
    "[true,2]",
  ]) {
    assert.throws(() => Segments.read(golden(bounds)), AssertionError, bounds);
  }
});
