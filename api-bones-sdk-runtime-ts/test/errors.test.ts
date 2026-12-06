// SPDX-License-Identifier: MIT
import { describe, expect, it } from "vitest";
import { BonesError, PageError, isCursorRejected, wireFactsLine } from "../src/index.js";

const init = { code: "CURSOR_EXPIRED", emitter: "example", platform: "BAD_REQUEST", connectCode: "invalid_argument", message: "cursor expired" };

describe("errors", () => {
  it("a page error is a bones error carrying what was delivered", () => {
    const error = new PageError(init, { kind: "cursor_expired", deliveredPages: 2, deliveredItems: 40 });
    expect(error).toBeInstanceOf(BonesError);
    expect(error.kind).toBe("cursor_expired");
    expect([error.deliveredPages, error.deliveredItems]).toEqual([2, 40]);
    expect(error.code).toBe("CURSOR_EXPIRED");
    expect(error.platform).toBe("BAD_REQUEST");
    expect(error.args).toEqual({});
  });

  it.each(["cursor_invalid", "cursor_expired", "cursor_query_mismatch"] as const)("%s is a rejected cursor", (kind) => {
    expect(isCursorRejected(new PageError(init, { kind, deliveredPages: 0, deliveredItems: 0 }))).toBe(true);
  });

  it("a failed call and a non-page value are not a rejected cursor", () => {
    expect(isCursorRejected(new PageError(init, { kind: "rpc", deliveredPages: 0, deliveredItems: 0 }))).toBe(false);
    expect(isCursorRejected(new BonesError(init))).toBe(false);
    expect(isCursorRejected("cursor_invalid")).toBe(false);
    expect(isCursorRejected(undefined)).toBe(false);
  });
});

describe("BonesError", () => {
  it("carries the wait a refusal named, and null when it named none", () => {
    expect(new BonesError(init).retryAfterMs).toBeNull();
    expect(new BonesError({ ...init, retryAfterMs: 1500 }).retryAfterMs).toBe(1500);
  });
});

describe("wireFactsLine", () => {
  it("prints every fact in the Rust order, an IPv6 remote bracketed and the expiry to the second", () => {
    const presented = { spiffeId: "spiffe://td/svc/a", leafSha256: "ab".repeat(32), notAfter: new Date(Date.UTC(2026, 0, 2, 3, 4, 5, 900)) };
    expect(
      wireFactsLine({ remoteAddress: "::1", remotePort: 443, stage: "after_request_write", tlsVersion: "TLSv1.3", alpn: "h2", bytesWritten: 10, bytesRead: 0, errorCode: "canceled", presented }),
    ).toBe(
      `remote=[::1]:443 stage=after_request_write tls_version=TLSv1.3 alpn=h2 bytes_written=10 bytes_read=0 error_code=canceled spiffe_id=spiffe://td/svc/a leaf_sha256=${"ab".repeat(32)} not_after=2026-01-02T03:04:05Z`,
    );
  });

  it("prints unknown for every missing value", () => {
    expect(wireFactsLine({ stage: "dns", errorCode: "dns_failed" })).toBe(
      "remote=unknown stage=dns tls_version=unknown alpn=unknown bytes_written=unknown bytes_read=unknown error_code=dns_failed spiffe_id=unknown leaf_sha256=unknown not_after=unknown",
    );
  });
});
