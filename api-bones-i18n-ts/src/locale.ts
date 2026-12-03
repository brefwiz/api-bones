// SPDX-License-Identifier: MIT
/**
 * The platform locale registry, Accept-Language negotiation and stored content
 * locales. The Rust counterpart is `src/locale.rs` of the `api-bones-i18n`
 * crate, and both answer the same shared fixtures.
 */

// ---------------------------------------------------------------------------
// Locale negotiation: the committed copy of the platform locale registry.

export const DEFAULT_LOCALE = "en";
export const PLATFORM_LOCALES: readonly string[] = [
  "en", "fr", "de", "es", "it", "pt-BR", "nl", "sv", "da", "fi", "nb", "pl", "cs", "sk", "sl",
  "hr", "hu", "ro", "bg", "el", "et", "lv", "lt", "tr", "ja", "ko", "zh-Hans", "he", "ar",
];
/** The locales kept for UI and error text beside the platform set. */
export const KEPT_LOCALES: readonly string[] = ["ty-PF"];
/** Every locale UI and error text is negotiated over: the platform set, then the kept locales. */
export const UI_LOCALES: readonly string[] = [...PLATFORM_LOCALES, ...KEPT_LOCALES];
/**
 * How a kept locale CLDR has no data for is formatted: `format` supplies number,
 * date and time data, `plural` the plural rules. `ja` selects the `other`
 * category only, so a `ty-PF` message writes `other` and, where it needs them,
 * `=N` branches. The host's `Intl` is never asked to resolve such a locale.
 */
export const FORMAT_LOCALES: Readonly<Record<string, { readonly format: string; readonly plural: string }>> = {
  "ty-PF": { format: "fr-PF", plural: "ja" },
};
export const LOCALE_ALIASES: Readonly<Record<string, string>> = {
  no: "nb",
  nn: "nb",
  iw: "he",
  pt: "pt-BR",
  zh: "zh-Hans",
  "zh-cn": "zh-Hans",
  "zh-sg": "zh-Hans",
};

// BCP 47 and RFC 4647 compare ASCII case-insensitively, as Rust's
// `to_ascii_lowercase`: a non-ASCII letter such as the Kelvin sign stays itself.
function asciiLower(text: string): string {
  return text.replace(/[A-Z]/g, (letter) => letter.toLowerCase());
}

// Unicode `White_Space`, the set Rust's `str::trim` strips. `String#trim` differs:
// it strips U+FEFF and keeps U+0085.
const WHITE_SPACE = /[\t\n\v\f\r \u0085\u00a0\u1680\u2000-\u200a\u2028\u2029\u202f\u205f\u3000]/;

function rustTrim(text: string): string {
  let start = 0;
  let end = text.length;
  while (start < end && WHITE_SPACE.test(text.charAt(start))) start++;
  while (end > start && WHITE_SPACE.test(text.charAt(end - 1))) end--;
  return text.slice(start, end);
}

function exactLocale(lower: string): string | undefined {
  return (
    UI_LOCALES.find((code) => asciiLower(code) === lower) ??
    (Object.prototype.hasOwnProperty.call(LOCALE_ALIASES, lower) ? LOCALE_ALIASES[lower] : undefined)
  );
}

/**
 * The UI locale one tag selects: trim, `_` to `-`, case-insensitive; the
 * exact code, else an alias, else the language subtag (through the aliases,
 * else the kept locale of that language). A `zh-*` tag selects `zh-Hans` by its language only when a subtag
 * is `hans`. `*` and the empty tag select nothing.
 */
export function matchLocale(tag: string): string | undefined {
  const lower = asciiLower(rustTrim(tag).replaceAll("_", "-"));
  if (lower === "" || lower === "*") return undefined;
  const exact = exactLocale(lower);
  if (exact) return exact;
  const [language, ...subtags] = lower.split("-");
  if (language === "zh") return subtags.includes("hans") ? "zh-Hans" : undefined;
  return exactLocale(language) ?? KEPT_LOCALES.find((code) => contentLanguageOf(code) === language);
}

// The forms a Rust `f64` parse accepts. `inf` and `nan` parse, so a later
// `q` overrides them; the range check refuses them as a final value.
const QUALITY_NUMBER = /^[+-]?((\d+(\.\d*)?|\.\d+)(e[+-]?\d+)?|inf(inity)?|nan)$/i;

// Any `q` that is not a number refuses the whole entry. Rust counterpart: `quality`.
function quality(params: string): number | undefined {
  let q = 1;
  for (const raw of params.split(";")) {
    const param = rustTrim(raw);
    if (param.startsWith("q=") || param.startsWith("Q=")) {
      const text = rustTrim(param.slice(2));
      if (!QUALITY_NUMBER.test(text)) return undefined;
      q = Number(text);
    }
  }
  return Number.isFinite(q) && q > 0 && q <= 1 ? q : undefined;
}

/** A BCP 47 tag or an Accept-Language value, as a UI locale. */
export function negotiateLocale(requested: string): string {
  const entries: Array<{ q: number; tag: string }> = [];
  for (const entry of requested.split(",")) {
    const cut = entry.indexOf(";");
    const q = quality(cut < 0 ? "" : entry.slice(cut + 1));
    if (q !== undefined) entries.push({ q, tag: cut < 0 ? entry : entry.slice(0, cut) });
  }
  entries.sort((a, b) => b.q - a.q);
  for (const { tag } of entries) {
    const matched = matchLocale(tag);
    if (matched) return matched;
  }
  return DEFAULT_LOCALE;
}

// ---------------------------------------------------------------------------
// Stored content locales: per-locale content keeps its tag as written.
// Rust counterpart: `canonical_tag` and `pick_content_locale`, same fixture.

const MAX_TAG_LEN = 35;
const ALPHANUMERIC = /^[A-Za-z0-9]+$/;
const ALPHABETIC = /^[A-Za-z]+$/;

/**
 * The canonical BCP 47 form of a language tag, for stored content, or `null`
 * when the text is not a language tag.
 *
 * The language is lower case, a four-letter script title case, a two-letter
 * region upper case, everything else lower case; `_` reads as `-` and
 * surrounding blanks are trimmed. Any well-formed tag is accepted, not only
 * the platform's locales: a tour written for French Polynesia is `ty-PF`.
 *
 * The rules are api-bones' own, written out rather than delegated to
 * `Intl.getCanonicalLocales`, whose accept/reject set and output depend on the
 * runtime's CLDR data (it resolves extlangs and aliases, and rejects tags the
 * platform stores). Rules: at most 35 characters;
 * subtags of 1 to 8 ASCII letters or digits; a 2 or 3 letter language first;
 * a single-character subtag opens an extension whose remaining subtags are
 * kept lower case, and a tag may not end on that singleton.
 */
export function canonicalTag(raw: string): string | null {
  const tag = rustTrim(raw).replace(/_/g, "-");
  if (tag === "" || tag.length > MAX_TAG_LEN) return null;
  const out: string[] = [];
  let afterSingleton = false;
  const subtags = tag.split("-");
  for (let index = 0; index < subtags.length; index++) {
    const subtag = subtags[index] as string;
    if (subtag.length === 0 || subtag.length > 8 || !ALPHANUMERIC.test(subtag)) return null;
    const lower = asciiLower(subtag);
    const alphabetic = ALPHABETIC.test(subtag);
    if (index === 0) {
      if (subtag.length < 2 || subtag.length > 3 || !alphabetic) return null;
      out.push(lower);
    } else if (afterSingleton) {
      out.push(lower);
    } else if (subtag.length === 1) {
      afterSingleton = true;
      out.push(lower);
    } else if (subtag.length === 4 && alphabetic) {
      out.push(lower.charAt(0).toUpperCase() + lower.slice(1));
    } else if (subtag.length === 2 && alphabetic) {
      out.push(subtag.toUpperCase());
    } else {
      out.push(lower);
    }
  }
  if (afterSingleton && (out[out.length - 1] as string).length === 1) return null;
  return out.join("-");
}

function requestedContentTags(acceptLanguage: string): string[] {
  const entries: { q: number; tag: string }[] = [];
  for (const entry of acceptLanguage.split(",")) {
    const at = entry.indexOf(";");
    const tag = at < 0 ? entry : entry.slice(0, at);
    const q = quality(at < 0 ? "" : entry.slice(at + 1));
    const canonical = canonicalTag(tag);
    if (q !== undefined && canonical !== null) entries.push({ q, tag: canonical });
  }
  return entries.sort((a, b) => b.q - a.q).map((e) => e.tag);
}

function contentLanguageOf(tag: string): string {
  return tag.split("-")[0] as string;
}

function sameContentLanguage(a: string, b: string): boolean {
  const x = matchLocale(a);
  const y = matchLocale(b);
  if (x !== undefined && y !== undefined) return x === y;
  if (x === undefined && y === undefined) {
    return asciiLower(contentLanguageOf(rustTrim(a))) === asciiLower(contentLanguageOf(rustTrim(b)));
  }
  return false;
}

/**
 * The locale of stored per-locale content a reader is served.
 *
 * Stored content tags are not UI locales: `fr-CA` and `ty-PF` are kept as
 * written. For each tag the reader asks for (`acceptLanguage`, by `q`): the
 * same canonical tag in `available`, else the first available tag of the same
 * language (both select the same platform locale through `matchLocale`, or
 * both are outside the registry with the same language subtag; `zh-Hant` is
 * not `zh-Hans`). When nothing matches: `primary` if available, else the first
 * available tag. Never empty: with nothing available the answer is `primary`.
 */
export function pickContentLocale(
  acceptLanguage: string,
  available: readonly string[],
  primary: string,
): string {
  const key = (tag: string): string => canonicalTag(tag) ?? tag;
  const keys = available.map(key);
  for (const wanted of requestedContentTags(acceptLanguage)) {
    const exact = keys.indexOf(wanted);
    if (exact >= 0) return available[exact] as string;
    const same = keys.findIndex((have) => sameContentLanguage(have, wanted));
    if (same >= 0) return available[same] as string;
  }
  const primaryAt = keys.indexOf(key(primary));
  if (primaryAt >= 0) return available[primaryAt] as string;
  return available.length > 0 ? (available[0] as string) : primary;
}
