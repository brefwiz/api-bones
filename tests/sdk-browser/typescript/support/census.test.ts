// SPDX-License-Identifier: MIT
import assert from "node:assert/strict";
import { test } from "node:test";

import { endpointsOfSurface, requiredEndpoints, unreached } from "./census.ts";

const methods = JSON.stringify({
  methods: [
    { export: "a__one", surface: "sdk-call", endpoints: ["p.Calls/One"] },
    { export: "a__open", surface: "sdk-browser-host", endpoints: ["p.Session/Open", "p.Session/Who"] },
    { export: "a__who", surface: "sdk-browser-host", endpoints: ["p.Session/Who"] },
    { export: "a__draft", surface: "sdk-browser-host", endpoints: [] },
    { export: "a__bare", surface: "sdk-browser-host" },
  ],
});

test("the endpoints of a surface are those of its exports, once each and sorted", () => {
  assert.deepEqual(endpointsOfSurface(methods, "sdk-browser-host"), ["p.Session/Open", "p.Session/Who"]);
  assert.deepEqual(endpointsOfSurface(methods, "sdk-call"), ["p.Calls/One"]);
});

test("a surface no export is on, and a document without methods, have no endpoint", () => {
  assert.deepEqual(endpointsOfSurface(methods, "other"), []);
  assert.deepEqual(endpointsOfSurface("{}", "sdk-browser-host"), []);
});

test("an endpoint is unreached until a request path names it", () => {
  const endpoints = ["p.Session/Open", "p.Session/Who"];
  assert.deepEqual(unreached(endpoints, []), endpoints);
  assert.deepEqual(unreached(endpoints, ["/p.Session/Open"]), ["p.Session/Who"]);
  assert.deepEqual(unreached(endpoints, new Set(["/p.Session/Open", "/p.Session/Who", "/other"])), []);
  assert.deepEqual(unreached(endpoints, ["p.Session/Open"]), endpoints, "a path is rooted at /");
  assert.deepEqual(unreached([], ["/p.Session/Open"]), []);
});

test("the census requires the endpoints of the surface", () => {
  assert.deepEqual(requiredEndpoints(methods, "sdk-call"), ["p.Calls/One"]);
});

test("a document with no endpoint on the surface fails the lane and names the surface", () => {
  assert.throws(() => requiredEndpoints(methods, "sdk-host-capability"), /sdk-host-capability surface/);
  assert.throws(() => requiredEndpoints("{}", "sdk-browser-host"), /sdk-browser-host surface/);
});
