// SPDX-License-Identifier: MIT
import { canonicalTag } from "@brefwiz/api-bones-i18n";
import type { Interceptor } from "@connectrpc/connect";

/** The locale the viewer is reading in, as a BCP 47 tag; nothing when none is chosen. */
export type LocaleSource = () => string | null | undefined;

// A registered symbol, so every bundled copy of this package on a page reads
// the one source the page published.
const SLOT = /* @__PURE__ */ Symbol.for("@brefwiz/api-bones-connect.locale-source");
const published = globalThis as { [SLOT]?: LocaleSource };

/**
 * Publish the page's active locale to every platform client. The latest source
 * wins; the returned function withdraws it, and does nothing once another
 * source has replaced it.
 */
export function setLocaleSource(source: LocaleSource): () => void {
  published[SLOT] = source;
  return () => { if (published[SLOT] === source) delete published[SLOT]; };
}

/** The canonical tag of the published locale; nothing for no locale or a malformed tag. */
export function activeLocale(): string | undefined {
  const raw = published[SLOT]?.();
  return raw ? (canonicalTag(raw) ?? undefined) : undefined;
}

/** `header` naming the active locale in `Accept-Language`, unless it already names one. */
export function withLocale(header: HeadersInit | undefined): HeadersInit | undefined {
  const tag = activeLocale();
  if (!tag) return header;
  const headers = new Headers(header);
  if (!headers.has("accept-language")) headers.set("accept-language", tag);
  return headers;
}

/**
 * Sends the published locale as `Accept-Language`. With no active locale the
 * header is left unset, so a browser sends its own; a value the caller set is
 * kept. `createPlatformClient` already does this, so only a client built another
 * way installs it.
 */
export function localeInterceptor(): Interceptor {
  return next => req => {
    const tag = activeLocale();
    if (tag && !req.header.has("accept-language")) req.header.set("accept-language", tag);
    return next(req);
  };
}
