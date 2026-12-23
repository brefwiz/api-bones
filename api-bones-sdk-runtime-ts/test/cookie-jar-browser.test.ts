// SPDX-License-Identifier: MIT
import { describe, expect, it } from "vitest";
import { browserBffSession, cookieJar, hostOf, JsSpanSink } from "../src/browser.js";

describe("the browser entry", () => {
  it("leaves the cookies of a backend-for-frontend session to the browser", () => {
    const session = browserBffSession();
    expect(session).toEqual({ credential: "anonymous" });
    expect(hostOf(session, new JsSpanSink()).cookieJar).toBeNull();
  });

  it("refuses a session naming a client identity", () => {
    const clientIdentity = { chainPem: "chain", keyPem: "key", trustPem: "trust" };
    expect(() => hostOf({ credential: "anonymous", clientIdentity }, new JsSpanSink())).toThrow(/presents its own certificates/);
    const serverTrust = { trustPem: "trust", serverSpiffeId: "spiffe://acme/api" };
    expect(() => hostOf({ credential: "anonymous", serverTrust }, new JsSpanSink())).toThrow(/verifies its own servers/);
  });

  it("refuses a session naming a cookie jar", () => {
    expect(() => hostOf({ credential: "anonymous", cookieJar: cookieJar() }, new JsSpanSink())).toThrow(/keeps its own cookies/);
  });
});
