// SPDX-License-Identifier: MIT
import { readFileSync } from "node:fs";
import { createServer } from "node:http";
import type { AddressInfo } from "node:net";
import { EmptySchema, StringValueSchema } from "@bufbuild/protobuf/wkt";
import type { Interceptor } from "@connectrpc/connect";
import { describe, expect, it } from "vitest";

import { descriptors, policy } from "../../tests/typescript/steps/csrf_fixtures.ts";
import { configureNodeConnectTransport } from "./node.js";
import { makeSdkClientInterceptor, SDK_HEADER } from "./sdk-client.js";
import { configureConnectTransport } from "./web.js";

const { version } = JSON.parse(readFileSync(new URL("../package.json", import.meta.url), "utf8")) as {
  version: string;
};

async function sent(interceptor: Interceptor, header: Headers): Promise<string | null> {
  let seen: string | null = null;
  const next = async (request: { header: Headers }) => {
    seen = request.header.get(SDK_HEADER);
    return {};
  };
  await interceptor(next as unknown as Parameters<Interceptor>[0])({
    header,
  } as unknown as Parameters<ReturnType<Interceptor>>[0]);
  return seen;
}

describe("makeSdkClientInterceptor", () => {
  it("states this package and the node runtime", async () => {
    expect(await sent(makeSdkClientInterceptor(), new Headers())).toBe(
      `typescript/${version};core=${version};runtime=node`,
    );
  });

  it("keeps the one value already set", async () => {
    const own = "typescript/9.9.9;core=8.8.8;runtime=node";
    const header = new Headers({ [SDK_HEADER]: own });
    expect(await sent(makeSdkClientInterceptor(), header)).toBe(own);
  });
});

describe("the browser transport", () => {
  const { unary } = descriptors(StringValueSchema, EmptySchema);

  async function onWire(baseUrl: string, interceptors: Interceptor[] = []): Promise<string | null> {
    let seen: string | null = null;
    const fetch: typeof globalThis.fetch = async (_input, init) => {
      seen = new Headers(init?.headers).get(SDK_HEADER);
      return new Response(new Uint8Array(), { status: 200, headers: { "content-type": "application/proto" } });
    };
    const transport = configureConnectTransport({ baseUrl, profile: "webapp", policy, fetch, interceptors });
    await transport.unary(unary("Book"), undefined, undefined, undefined, { value: "x" });
    return seen;
  }

  it("states this package and the browser runtime", async () => {
    expect(await onWire("https://sdk-a.example.com/app")).toBe(
      `typescript/${version};core=${version};runtime=browser`,
    );
  });

  it("sends the value a product interceptor set", async () => {
    const own = "typescript/9.9.9;core=8.8.8;runtime=browser";
    const product: Interceptor = (next) => (request) => {
      request.header.set(SDK_HEADER, own);
      return next(request);
    };
    expect(await onWire("https://sdk-b.example.com/app", [product])).toBe(own);
  });
});

describe("the Node transport", () => {
  const { unary } = descriptors(StringValueSchema, EmptySchema);

  async function onWire(interceptors: Interceptor[] = []): Promise<string | string[] | undefined> {
    let seen: string | string[] | undefined;
    const server = createServer((request, response) => {
      seen = request.headers[SDK_HEADER];
      request.resume();
      request.on("end", () => response.writeHead(200, { "content-type": "application/proto" }).end());
    });
    await new Promise<void>((listening) => server.listen(0, "127.0.0.1", listening));
    const baseUrl = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;
    const transport = await configureNodeConnectTransport({ baseUrl, httpVersion: "1.1", profile: "service", policy, interceptors });
    try {
      await transport.unary(unary("Book"), undefined, undefined, undefined, { value: "x" });
      return seen;
    } finally {
      transport.close();
      server.close();
    }
  }

  it("states this package and the node runtime", async () => {
    expect(await onWire()).toBe(`typescript/${version};core=${version};runtime=node`);
  });

  it("sends the value a product interceptor set", async () => {
    const own = "typescript/9.9.9;core=8.8.8;runtime=node";
    const product: Interceptor = (next) => (request) => {
      request.header.set(SDK_HEADER, own);
      return next(request);
    };
    expect(await onWire([product])).toBe(own);
  });
});
