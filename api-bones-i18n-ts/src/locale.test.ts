// SPDX-License-Identifier: MIT
import { readFileSync } from "node:fs";

import { describe, expect, it } from "vitest";

import {
  canonicalTag,
  DEFAULT_LOCALE,
  FORMAT_LOCALES,
  KEPT_LOCALES,
  LOCALE_ALIASES,
  matchLocale,
  negotiateLocale,
  pickContentLocale,
  PLATFORM_LOCALES,
  UI_LOCALES,
} from "./index.js";

const fixture = <T>(name: string): T =>
  JSON.parse(readFileSync(new URL(`../../tests/features/fixtures/error_localization/${name}`, import.meta.url), "utf8"));

interface ContentLocaleCase {
  readonly name: string;
  readonly fn: "canonical_tag" | "pick_content_locale";
  readonly tag?: string;
  readonly accept_language?: string;
  readonly available?: readonly string[];
  readonly primary?: string;
  readonly expect: string | null;
}

describe("stored content locales (shared fixture)", () => {
  const cases = fixture<readonly ContentLocaleCase[]>("content_locale_cases.json");
  it("reads the fixture", () => {
    expect(cases.length).toBeGreaterThan(0);
  });
  for (const c of cases) {
    it(c.name, () => {
      if (c.fn === "canonical_tag") {
        expect(canonicalTag(c.tag ?? "")).toBe(c.expect);
      } else {
        expect(pickContentLocale(c.accept_language ?? "", c.available ?? [], c.primary ?? "")).toBe(c.expect);
      }
    });
  }
});

describe("platform locale registry", () => {
  it("equals the committed copy of the platform locale registry", () => {
    const committed = fixture<{ default: string; locales: string[]; kept: string[]; formats: Record<string, { format: string; plural: string }>; aliases: Record<string, string> }>(
      "platform_locales.json",
    );
    expect(DEFAULT_LOCALE).toBe(committed.default);
    expect(PLATFORM_LOCALES).toEqual(committed.locales);
    expect(KEPT_LOCALES).toEqual(committed.kept);
    expect(FORMAT_LOCALES).toEqual(committed.formats);
    expect(UI_LOCALES).toEqual([...committed.locales, ...committed.kept]);
    expect(LOCALE_ALIASES).toEqual(committed.aliases);
  });
});

describe("matchLocale", () => {
  const cases: ReadonlyArray<readonly [string, string | undefined]> = [
    ["fr", "fr"],
    [" FR ", "fr"],
    ["pt_br", "pt-BR"],
    ["pt-PT", "pt-BR"],
    ["pt", "pt-BR"],
    ["fr-CA", "fr"],
    ["en-GB", "en"],
    ["no", "nb"],
    ["no-NO", "nb"],
    ["nn-NO", "nb"],
    ["iw", "he"],
    ["zh", "zh-Hans"],
    ["zh-CN", "zh-Hans"],
    ["zh-sg", "zh-Hans"],
    ["zh-Hans-CN", "zh-Hans"],
    ["zh-hans", "zh-Hans"],
    ["zh-Hant", undefined],
    ["zh-TW", undefined],
    ["ty-PF", "ty-PF"],
    [" TY_pf ", "ty-PF"],
    ["ty", "ty-PF"],
    ["ty-FR", "ty-PF"],
    ["fr-PF", "fr"],
    ["*", undefined],
    ["", undefined],
    ["  ", undefined],
    ["xx", undefined],
    ["Ko", undefined],
  ];
  for (const [tag, want] of cases) {
    it(`matches ${JSON.stringify(tag)}`, () => {
      expect(matchLocale(tag)).toBe(want);
    });
  }
});

describe("negotiateLocale", () => {
  it("matches tags, aliases and Accept-Language values", () => {
    expect(negotiateLocale("fr-CA")).toBe("fr");
    expect(negotiateLocale("pt")).toBe("pt-BR");
    expect(negotiateLocale("zh-TW")).toBe(DEFAULT_LOCALE);
    expect(negotiateLocale("de;q=0.5, fr;q=0.9")).toBe("fr");
    expect(negotiateLocale("de, fr")).toBe("de");
    expect(negotiateLocale("fr;q=0, de;q=0.1")).toBe("de");
    expect(negotiateLocale("*")).toBe("en");
    expect(PLATFORM_LOCALES).toHaveLength(29);
    expect(LOCALE_ALIASES.iw).toBe("he");
  });

  it("negotiates a tag and a header", () => {
    expect(negotiateLocale("fr")).toBe("fr");
    expect(negotiateLocale("xx")).toBe("en");
    expect(negotiateLocale("")).toBe("en");
    expect(negotiateLocale("xx, fr;q=0.3")).toBe("fr");
    expect(negotiateLocale("fr;q=0")).toBe("en");
    expect(negotiateLocale("*, es;q=0.4")).toBe("es");
    expect(negotiateLocale("fr;q=abc, it")).toBe("it");
    expect(negotiateLocale("zh-TW, ja;q=0.2")).toBe("ja");
  });

  it("refuses a long digit run that is not a number", () => {
    expect(negotiateLocale(`fr;q=${"1".repeat(100_000)}x, de`)).toBe("de");
  });

  it("lower-cases ASCII only", () => {
    expect(negotiateLocale("Ko")).toBe("en");
  });
});
