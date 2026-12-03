// SPDX-License-Identifier: MIT
import type { Interceptor } from "@connectrpc/connect";
import { afterEach, describe, expect, it } from "vitest";

import { localeInterceptor, setLocaleSource, withLocale, type LocaleSource } from "./locale.js";
import { listCall, type ListConfig } from "./page.js";
import { RevisionCache } from "./revision-cache.js";

let withdraw: (() => void) | undefined;
afterEach(() => { withdraw?.(); withdraw = undefined; });

function publish(source: LocaleSource): void {
  withdraw = setLocaleSource(source);
}

async function sent(header = new Headers()): Promise<string | null> {
  const interceptor: Interceptor = localeInterceptor();
  await interceptor(async () => ({}) as never)({ header } as never);
  return header.get("accept-language");
}

describe("locale", () => {
  it("sends the canonical tag of the published locale", async () => {
    publish(() => "pt_br");
    expect(await sent()).toBe("pt-BR");
  });

  it("leaves the header unset with no locale or a malformed one", async () => {
    expect(await sent()).toBeNull();
    publish(() => null);
    expect(await sent()).toBeNull();
    publish(() => "fr, en;q=0.5");
    expect(await sent()).toBeNull();
    expect(withLocale(undefined)).toBeUndefined();
  });

  it("keeps a header the caller set", async () => {
    publish(() => "fr");
    expect(await sent(new Headers({ "accept-language": "de" }))).toBe("de");
  });

  it("withdraws only its own published source", async () => {
    const first = setLocaleSource(() => "fr");
    publish(() => "de");
    first();
    expect(await sent()).toBe("de");
  });

  it("does not replay a list cached in another locale", async () => {
    const revisions: (string | null)[] = [];
    const config: ListConfig<number> = {
      method: "/Numbers/List",
      paging: { kind: "unary", itemField: "items", pageField: "page", requestPageField: "page" },
      cache: new RevisionCache(() => "ada"),
    };
    const walk = async () => {
      const call = listCall<number>(async (_request, options) => {
        revisions.push(new Headers(options.headers).get("if-none-match"));
        return { items: [1], page: { nextCursor: "", revision: "r1" } };
      }, {}, config);
      for await (const _page of call.pages()) { /* drain */ }
    };
    let locale = "en";
    withdraw = setLocaleSource(() => locale);
    await walk();
    locale = "fr";
    await walk();
    locale = "en";
    await walk();
    expect(revisions).toEqual([null, null, '"r1"']);
  });
});
