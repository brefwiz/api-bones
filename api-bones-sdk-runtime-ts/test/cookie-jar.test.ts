// SPDX-License-Identifier: MIT
import { create, toBinary } from "@bufbuild/protobuf";
import { inspect } from "node:util";
import { describe, expect, it } from "vitest";
import { cookieJar } from "../src/cookie-jar.js";
import { CookieJarStateSchema } from "../src/generated/bones/sdk/v1/boundary_pb.js";
import { browserBffSession } from "../src/node.js";
import { hostOf } from "../src/session.js";
import { JsSpanSink } from "../src/spans.js";

const held = toBinary(
  CookieJarStateSchema,
  create(CookieJarStateSchema, { origin: "https://app.example.com", cookies: [{ name: "sid", value: "s3cret" }], csrfToken: "t0ken" }),
);

describe("the cookie jar of a session outside a browser", () => {
  it("answers the cookies and origin of the bytes the core stored", () => {
    const jar = cookieJar();
    expect(jar.origin).toBeUndefined();
    jar.store.store(held);
    expect(jar.origin).toBe("https://app.example.com");
    expect(jar.cookies()).toEqual([{ name: "sid", value: "s3cret" }]);
  });

  it("shows no value when inspected or serialised", () => {
    const jar = cookieJar();
    jar.store.store(held);
    const shown = `${inspect(jar, { depth: 5 })}${JSON.stringify(jar)}`;
    expect(shown).not.toContain("s3cret");
    expect(shown).not.toContain("t0ken");
  });

  it("names the page origin it was made for", () => {
    expect(cookieJar("https://app.example.com").origin).toBe("https://app.example.com");
  });

  it("is handed to the core as the one store every client of the session shares", () => {
    const session = browserBffSession();
    expect(session.credential).toBe("anonymous");
    const sink = new JsSpanSink();
    expect(hostOf(session, sink).cookieJar).toBe(session.cookieJar?.store);
    expect(hostOf(session, sink).cookieJar).toBe(hostOf(session, sink).cookieJar);
    expect(browserBffSession().cookieJar).not.toBe(session.cookieJar);
  });

  it("is absent from a session that names none", () => {
    expect(hostOf({ credential: "anonymous" }, new JsSpanSink()).cookieJar).toBeNull();
  });
});
