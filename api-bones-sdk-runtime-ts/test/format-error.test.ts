// SPDX-License-Identifier: MIT
import { readFileSync } from "node:fs";
import { join, relative } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import * as runtime from "../src/index.js";
import { BonesError, FormatErrorOptionError, makeErrorFormatter, type FormatErrorBinding, type ResolveInput, type Resolved } from "../src/index.js";
import { filesUnder } from "./files-under.js";

const packageRoot = fileURLToPath(new URL("..", import.meta.url));

function failure(code: string, args: BonesError["args"] = {}, emitter = "example", platform = "NOT_FOUND"): BonesError {
  return new BonesError({ code, emitter, platform, connectCode: "not_found", message: "diagnostic text", args });
}

/** A binding that answers `answer` and records what crossed it. */
function binding(answer: Resolved | ((error: ResolveInput, locale: string) => Resolved)): { binding: FormatErrorBinding; calls: Array<{ error: ResolveInput; locale: string }> } {
  const calls: Array<{ error: ResolveInput; locale: string }> = [];
  return {
    calls,
    binding: {
      resolve_error(error, locale) {
        calls.push({ error, locale });
        return typeof answer === "function" ? answer(error, locale) : answer;
      },
    },
  };
}

function formatterOf(answer: Resolved | ((error: ResolveInput, locale: string) => Resolved)): ReturnType<typeof makeErrorFormatter> {
  return makeErrorFormatter(binding(answer).binding);
}

const en = (titlePattern: string, hintPattern?: string, args: Resolved["args"] = {}): Resolved => ({
  tag: "en",
  formatTag: "en",
  pluralTag: "en",
  titlePattern,
  ...(hintPattern === undefined ? {} : { hintPattern }),
  args,
});

/** What the formatter throws for a refused time zone, or `undefined` when it formats. */
function refusal(timeZone: string): unknown {
  try {
    formatterOf(en("fine"))(failure("CUSTOMER_MISSING"), "en", { timeZone });
  } catch (error) {
    return error;
  }
  return undefined;
}

/** Source text with comments removed: prose may name what the code must not do. */
function code(path: string): string {
  return readFileSync(path, "utf8").replace(/\/\*[\s\S]*?\*\/|\/\/.*$/gm, "");
}

describe("the package ships no catalogue and holds no fallback chain", () => {
  it("exports no registration and no catalogue store", () => {
    expect(Object.keys(runtime)).not.toContain("registerErrorCatalog");
    expect(Object.keys(runtime)).not.toContain("formatError");
    expect(Object.keys(runtime)).toContain("makeErrorFormatter");
  });

  it("holds no registration, no catalogue entry and no key chain in its sources", () => {
    const sources = filesUnder(join(packageRoot, "src"));
    expect(sources.filter((path) => !path.endsWith(".ts")).map((path) => relative(packageRoot, path))).toEqual([]);
    for (const path of sources) {
      const text = code(path);
      const where = relative(packageRoot, path);
      expect({ where, call: /registerErrorCatalog/.exec(text)?.[0] }).toEqual({ where, call: undefined });
      expect({ where, entry: /\.errors\.[A-Z_]+/.exec(text)?.[0] }).toEqual({ where, entry: undefined });
      expect({ where, locale: /negotiate_locale|negotiateLocale|matchLocale|PLATFORM_LOCALES/.exec(text)?.[0] }).toEqual({ where, locale: undefined });
    }
    const manifest = JSON.parse(readFileSync(join(packageRoot, "package.json"), "utf8")) as { files: string[] };
    expect(manifest.files).toEqual(["dist", "LICENSE"]);
  });
});

describe("makeErrorFormatter", () => {
  it("hands Rust the identity of the error and the locale as asked, and nothing else", () => {
    const bound = binding(en("fine"));
    const args = { name: "Ada" };
    makeErrorFormatter(bound.binding)(failure("CUSTOMER_MISSING", args, "svc", "CONFLICT"), "fr-CA");
    expect(bound.calls).toStrictEqual([
      { error: { code: "CUSTOMER_MISSING", emitter: "svc", platform: "CONFLICT", args: { name: "Ada" } }, locale: "fr-CA" },
    ]);
    expect(bound.calls[0]?.error.args).not.toBe(args);
  });

  it("formats the title pattern Rust answers with the error's arguments", () => {
    const format = formatterOf(en("No customer named {name}."));
    expect(format(failure("CUSTOMER_MISSING", { name: "Ada" }), "en")).toStrictEqual({ text: "No customer named Ada." });
  });

  it("formats plurals and numbers in the tag Rust negotiated, not the one the caller asked for", () => {
    const format = formatterOf({
      tag: "de",
      formatTag: "de",
      pluralTag: "de",
      titlePattern: "{count, plural, one {Ein Tag} other {# Tags}} von {limit, number}",
      args: {},
    });
    expect(format(failure("TAGS_LIMIT", { count: 3, limit: 1234567n }), "de-AT").text).toBe("3 Tags von 1.234.567");
  });

  it("formats numbers with the format tag and selects plurals with the plural tag", () => {
    const format = formatterOf({
      tag: "ty-PF",
      formatTag: "fr-PF",
      pluralTag: "ja",
      titlePattern: "{count, plural, one {one} other {other #}} {rate, number}",
      args: {},
    });
    const french = new Intl.NumberFormat("fr-PF");
    expect(format(failure("SEATS", { count: 1, rate: 1234.5 }), "ty-PF").text).toBe(`other ${french.format(1)} ${french.format(1234.5)}`);
  });

  it("formats dates and times in UTC unless a time zone is given", () => {
    const at = new Date(Date.UTC(2026, 10, 22, 20));
    const tokyo = { timeZone: "Asia/Tokyo" };
    const on = (tag: string, pattern: string) => formatterOf({ tag, formatTag: tag, pluralTag: tag, titlePattern: pattern, args: {} });
    const error = failure("DATE", { at });
    expect(on("en-GB", "{at, date, short}")(error, "en-GB").text).toBe("22/11/26");
    expect(on("en-GB", "{at, date, short}")(error, "en-GB", tokyo).text).toBe("23/11/26");
    expect(on("en-GB", "{at, time, short}")(error, "en-GB").text).toBe("20:00");
    expect(on("en-GB", "{at, time, short}")(error, "en-GB", tokyo).text).toBe("05:00");
    expect(on("en", "{at, date}")(error, "en").text).toBe("11/22/2026");
    expect(on("en", "{at, date}")(error, "en", tokyo).text).toBe("11/23/2026");
    expect(on("en", "{at, date, ::yMMMd}")(error, "en").text).toBe("Nov 22, 2026");
    expect(on("en", "{at, date, ::yMMMd}")(error, "en", tokyo).text).toBe("Nov 23, 2026");
    expect(on("en-GB", "{at, date, short}")(error, "en-GB", { timeZone: "UTC" }).text).toBe("22/11/26");
  });

  it("adds the hint when the answer has one and it formats", () => {
    const format = formatterOf(en("Title {n}", "Hint {n}"));
    expect(format(failure("A", { n: 1 }), "en")).toStrictEqual({ text: "Title 1", hint: "Hint 1" });
    expect(formatterOf(en("Title"))(failure("B"), "en")).toStrictEqual({ text: "Title" });
    expect(formatterOf(en("Title", ""))(failure("B"), "en")).toStrictEqual({ text: "Title" });
    expect(formatterOf(en("Title", "Hint {missing}"))(failure("B"), "en")).toStrictEqual({ text: "Title" });
  });

  it("renders no text for a pattern that does not format, never the code or the message", () => {
    expect(formatterOf(en("{unclosed"))(failure("BROKEN"), "en")).toStrictEqual({ text: "" });
    expect(formatterOf(en("Needs {name}"))(failure("NEEDS"), "en")).toStrictEqual({ text: "" });
    expect(formatterOf(en("", "Only a hint"))(failure("A"), "en")).toStrictEqual({ text: "", hint: "Only a hint" });
  });

  it("refuses rule locale_not_loaded when Rust refuses a locale whose chunk is missing", () => {
    const format = makeErrorFormatter({
      resolve_error() {
        throw "locale_not_loaded";
      },
    });
    const refused = (() => {
      try {
        format(failure("A"), "de");
      } catch (error) {
        return error;
      }
      return undefined;
    })();
    expect(refused).toBeInstanceOf(FormatErrorOptionError);
    expect(refused).toMatchObject({ name: "FormatErrorOptionError", rule: "locale_not_loaded", message: "option refused: locale_not_loaded" });
  });

  it("lets any other refusal from the binding through unchanged", () => {
    const failed = new Error("wasm trapped");
    const format = makeErrorFormatter({
      resolve_error() {
        throw failed;
      },
    });
    expect(() => format(failure("A"), "en")).toThrow(failed);
    const other = makeErrorFormatter({
      resolve_error() {
        throw "something_else";
      },
    });
    expect(() => other(failure("A"), "en")).toThrow("something_else");
  });

  it("checks the time zone before the binding is asked", () => {
    const bound = binding(en("fine"));
    expect(() => makeErrorFormatter(bound.binding)(failure("A"), "en", { timeZone: "Mars/Olympus" })).toThrow(FormatErrorOptionError);
    expect(bound.calls).toEqual([]);
  });
});

describe("a violation", () => {
  it("crosses the binding as its rule and arguments, with no identity of an error", () => {
    const { binding: bound, calls } = binding(en("at least {min, number}"));
    const violation = { field: "/name", message: "too short", rule: "min_length", args: { min: 3n } };
    expect(makeErrorFormatter(bound)(violation, "en")).toEqual({ text: "at least 3" });
    expect(calls.map((call) => call.error)).toEqual([{ code: "", emitter: "", platform: "", rule: "min_length", args: { min: 3n } }]);
  });
});

describe("the time zone option", () => {
  it.each(["", "+05:00", "-03:00", "Mars/Olympus"])("refuses %j before any lookup", (timeZone) => {
    const refused = refusal(timeZone);
    expect(refused).toBeInstanceOf(FormatErrorOptionError);
    expect(refused).toBeInstanceOf(Error);
    expect(refused).toMatchObject({ name: "FormatErrorOptionError", rule: "unknown_time_zone", message: "option refused: unknown_time_zone" });
  });

  it.each(["UTC", "Asia/Tokyo", "Europe/Paris"])("accepts %j", (timeZone) => {
    expect(refusal(timeZone)).toBeUndefined();
  });
});
