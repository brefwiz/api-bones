// SPDX-License-Identifier: MIT
import type { DescMethodUnary } from "@bufbuild/protobuf";
import { EmptySchema, StringValueSchema } from "@bufbuild/protobuf/wkt";
import { once } from "node:events";
import * as http from "node:http";
import * as http2 from "node:http2";
import type { AddressInfo } from "node:net";
import { afterEach, describe, expect, it } from "vitest";

import { configureNodeConnectTransport } from "./node.js";

const method = {
  kind: "rpc",
  name: "Get",
  localName: "get",
  parent: { typeName: "pkg.v1.Svc" },
  methodKind: "unary",
  input: StringValueSchema,
  output: EmptySchema,
  idempotency: 0,
  deprecated: false,
} as unknown as DescMethodUnary<typeof StringValueSchema, typeof EmptySchema>;

const closers: Array<() => void> = [];
afterEach(() => {
  for (const close of closers.splice(0)) close();
});

/** Records the request content-type of the one call it answers. */
async function listen(version: "1.1" | "2"): Promise<{ url: string; seen: Promise<string> }> {
  let report!: (contentType: string) => void;
  const seen = new Promise<string>((resolve) => (report = resolve));
  const server =
    version === "1.1"
      ? http.createServer((req, res) => {
          report(String(req.headers["content-type"]));
          res.writeHead(404).end();
        })
      : http2.createServer();
  if (version === "2") {
    (server as http2.Http2Server).on("stream", (stream, headers) => {
      report(String(headers["content-type"]));
      stream.respond({ ":status": 404 });
      stream.end();
    });
  }
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  closers.push(() => server.close());
  return { url: `http://127.0.0.1:${(server.address() as AddressInfo).port}`, seen };
}

describe.each(["1.1", "2"] as const)("useGrpcWeb over HTTP/%s", (httpVersion) => {
  it.each([
    [true, "application/grpc-web+proto"],
    [undefined, "application/proto"],
  ])("useGrpcWeb=%s sends %s", async (useGrpcWeb, expected) => {
    const peer = await listen(httpVersion);
    const transport = await configureNodeConnectTransport({
      baseUrl: peer.url,
      profile: "service",
      httpVersion,
      useGrpcWeb,
    });
    closers.push(() => transport.close());
    await transport.unary(method, undefined, undefined, undefined, { value: "x" }).catch(() => {});
    const contentType = await peer.seen;
    expect(contentType).toBe(expected);
    if (useGrpcWeb) expect(contentType.startsWith("application/grpc-web")).toBe(true);
  });
});
