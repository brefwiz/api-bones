// SPDX-License-Identifier: MIT
import { describe, expect, it } from "vitest";

import { formatMessage, MessageFormatError } from "./index.js";

const at = new Date(Date.UTC(2026, 10, 22, 20));

describe("formatMessage", () => {
  it("keeps literals and substitutes plain arguments", () => {
    expect(formatMessage("No customer named {name}. <b>", "en", { name: "Ada" })).toBe("No customer named Ada. <b>");
    expect(formatMessage("# { n }", "en", { n: 1 })).toBe("# 1");
  });

  it("formats numbers and percentages in the locale", () => {
    expect(formatMessage("{n, number}", "de", { n: 1234567n })).toBe("1.234.567");
    expect(formatMessage("{n, number}", "en", { n: 1234.5 })).toBe("1,234.5");
    expect(formatMessage("{n, number, percent}", "en", { n: 0.25 })).toBe("25%");
  });

  it.each(["short", "medium", "long", "full"] as const)("formats a strict %s date in the time zone", (style) => {
    for (const timeZone of ["UTC", "Asia/Tokyo"]) {
      expect(formatMessage(`{at, date, ${style}}`, "en", { at }, { timeZone, strict: true })).toBe(
        new Intl.DateTimeFormat("en", { dateStyle: style, timeZone }).format(at),
      );
    }
  });

  it.each(["short", "medium"] as const)("formats a strict %s time in the time zone", (style) => {
    for (const timeZone of ["UTC", "Asia/Tokyo"]) {
      expect(formatMessage(`{at, time, ${style}}`, "en", { at }, { timeZone, strict: true })).toBe(
        new Intl.DateTimeFormat("en", { timeStyle: style, timeZone }).format(at),
      );
    }
  });

  it.each([
    ["date", "short", "11/22/26"],
    ["date", "medium", "Nov 22, 2026"],
    ["date", "long", "November 22, 2026"],
    ["date", "full", "Sunday, November 22, 2026"],
    ["time", "short", "8:00 PM"],
    ["time", "medium", "8:00:00 PM"],
    ["time", "long", "8:00:00 PM UTC"],
    ["time", "full", "8:00:00 PM UTC"],
  ])("renders a %s styled %s unless strict with the intl-messageformat fields", (type, style, text) => {
    expect(formatMessage(`{at, ${type}, ${style}}`, "en", { at }).replace(/\s/gu, " ")).toBe(text);
  });

  it("selects ordinal branches unless strict", () => {
    const pattern = "{n, selectordinal, =0 {none} one {#st} two {#nd} few {#rd} other {#th}}";
    expect([0, 1, 2, 3, 4, 11, 21].map((n) => formatMessage(pattern, "en", { n }))).toEqual([
      "none",
      "1st",
      "2nd",
      "3rd",
      "4th",
      "11th",
      "21st",
    ]);
    expect(() => formatMessage(pattern, "en", { n: 1 }, { strict: true })).toThrow(MessageFormatError);
  });

  it("defaults to UTC", () => {
    expect(formatMessage("{at, time, short}", "en-GB", { at })).toBe("20:00");
  });

  it("formats a bare date or time and a field skeleton unless strict", () => {
    const on = (pattern: string) => formatMessage(pattern, "en", { at });
    const same = (options: Intl.DateTimeFormatOptions) => new Intl.DateTimeFormat("en", { ...options, timeZone: "UTC" }).format(at);
    expect(on("{at, date}")).toBe(same({}));
    expect(on("{at, time}")).toBe(same({ timeStyle: "medium" }));
    expect(on("{at, date, ::yMMMd}")).toBe(same({ year: "numeric", month: "short", day: "numeric" }));
    expect(on("{at, date, ::GGGGyyMMEEEE}")).toBe(same({ era: "long", year: "2-digit", month: "2-digit", weekday: "long" }));
    expect(on("{at, time, ::Hmmss}")).toBe(same({ hour: "numeric", hourCycle: "h23", minute: "2-digit", second: "2-digit" }));
    expect(on("{at, time, ::hmz}")).toBe(
      same({ hour: "numeric", hourCycle: "h12", minute: "numeric", timeZoneName: "short" }),
    );
    expect(on("{at, time, ::j}")).toBe(same({ hour: "numeric" }));
    for (const pattern of ["{at, date}", "{at, time}", "{at, date, ::yMMMd}"]) {
      expect(() => formatMessage(pattern, "en", { at }, { strict: true })).toThrow(MessageFormatError);
    }
  });

  it.each(["{at, date, ::}", "{at, date, ::Q}", "{at, date, ::ddd}", "{at, time, ::hH}", "{at, date, ::yMMMd/}"])(
    "refuses the skeleton %j",
    (pattern) => {
      expect(() => formatMessage(pattern, "en", { at })).toThrow(MessageFormatError);
    },
  );

  it("selects plural branches by exact value, then category, and fills #", () => {
    const pattern = "{n, plural, =0 {none} one {# day} other {# days}}";
    expect([0, 1, 1234].map((n) => formatMessage(pattern, "en", { n }))).toEqual(["none", "1 day", "1,234 days"]);
    expect(formatMessage(pattern, "en", { n: 0n })).toBe("none");
  });

  it("selects plurals with the plural locale and formats with the formatting locale", () => {
    const pattern = "{n, plural, one {one} other {other #}}";
    expect(formatMessage(pattern, "en", { n: 1 }, { pluralLocale: "ja" })).toBe("other 1");
  });

  it("reduces a plural past 2^53 without losing its residues", () => {
    expect(formatMessage("{n, plural, one {one} other {other}}", "ru", { n: 100000000000000000001n })).toBe("one");
  });

  it("selects by the exact string, falling to other", () => {
    const pattern = "{kind, select, team {Team} other {Other}}";
    expect(formatMessage(pattern, "en", { kind: "team" })).toBe("Team");
    expect(formatMessage(pattern, "en", { kind: "solo" })).toBe("Other");
  });

  it("nests, and reads # as text in a select inside a plural", () => {
    const pattern = "{n, plural, other {{kind, select, other {# of}} #}}";
    expect(formatMessage(pattern, "en", { n: 2, kind: "x" })).toBe("# of 2");
  });

  it.each([
    ["It''s {n}", "It's x"],
    ["l'équipe {n}", "l'équipe x"],
    ["'{n}'", "{n}"],
    ["a '{' b '}' c", "a { b } c"],
    ["'{n''s}'", "{n's}"],
    ["'{n} open", "{n} open"],
  ])("applies apostrophe quoting to %j", (pattern, text) => {
    expect(formatMessage(pattern, "fr", { n: "x" })).toBe(text);
  });

  it("quotes # only inside a plural", () => {
    expect(formatMessage("{n, plural, other {'#' is # }}", "en", { n: 2 })).toBe("# is 2 ");
    expect(formatMessage("'#'", "en", {})).toBe("'#'");
  });

  it.each([
    "{n, spellout}",
    "{n, number, integer}",
    "{n, date}",
    "{n, date, ::yMMMd}",
    "{n, plural, offset:1 one {a} other {b}}",
    "{n, plural, one {a}}",
    "{n, select, a {a}}",
    "{n, plural, several {a} other {b}}",
    "{n, plural, other {a} other {b}}",
    "{n, plural, =9007199254740992 {a} other {b}}",
    "{N}",
    "{my-arg}",
    "{n",
    "a } b",
    "{n, plural, one {a",
  ])("refuses %j", (pattern) => {
    expect(() => formatMessage(pattern, "en", { n: 1 })).toThrow(MessageFormatError);
  });

  it("refuses a missing argument and a value of the wrong type", () => {
    expect(() => formatMessage("{a}", "en", {})).toThrow(MessageFormatError);
    expect(() => formatMessage("{constructor}", "en", {})).toThrow(MessageFormatError);
    expect(() => formatMessage("{a, number}", "en", { a: "1" })).toThrow(MessageFormatError);
    expect(() => formatMessage("{a, date, short}", "en", { a: "now" })).toThrow(MessageFormatError);
  });

  it("holds values to the catalog rules when strict", () => {
    const strict = (pattern: string, a: unknown) => () => formatMessage(pattern, "en", { a }, { strict: true });
    expect(strict("{a}", 1)).toThrow(MessageFormatError);
    expect(strict("{a, select, other {x}}", 1)).toThrow(MessageFormatError);
    expect(strict("{a, date, short}", 0)).toThrow(MessageFormatError);
    expect(strict("{a, time, long}", at)).toThrow(MessageFormatError);
    expect(strict("{a, time, medium}", at)()).not.toBe("");
  });
});
