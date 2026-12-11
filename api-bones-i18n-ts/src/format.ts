// SPDX-License-Identifier: MIT
/**
 * Formats a pattern of the platform's `MessageFormat` subset with the runtime's
 * `Intl` data: literals, `{a}`, `{a, number}`, `{a, number, percent}`,
 * `{a, date|time, short|medium|long|full}`, `plural` and `select` with `#`, and
 * ICU apostrophe quoting. This is the grammar the `api-bones-i18n` crate parses,
 * and the only one `strict` mode takes, rendering styles as `Intl`'s `dateStyle`
 * and `timeStyle`. Otherwise `selectordinal` is taken too, a style names the date
 * and time fields `intl-messageformat` gives it by default, and a `date` or
 * `time` may have no style, or a `::` skeleton of date and time fields, and then
 * needs a `Date`. Anything else is refused.
 */

/** What a caller may pin when formatting. */
export interface FormatMessageOptions {
  /** The IANA time zone dates and times render in. Defaults to `UTC`. */
  readonly timeZone?: string;
  /** The locale whose plural rules select the branches. Defaults to the formatting locale. */
  readonly pluralLocale?: string;
  /**
   * Hold the values to the catalog rules: `{a}` and `select` need a string, a date
   * or time needs a `Date`, and a time is `short` or `medium`.
   */
  readonly strict?: boolean;
}

/** The pattern is outside the subset, or a value does not fit its placeholder. */
export class MessageFormatError extends Error {
  override name = "MessageFormatError";
}

type Style = "short" | "medium" | "long" | "full";

type Node =
  | { readonly type: "text"; readonly text: string }
  | { readonly type: "pound" }
  | { readonly type: "argument"; readonly name: string }
  | { readonly type: "number"; readonly name: string; readonly percent: boolean }
  | { readonly type: "date" | "time"; readonly name: string; readonly style: Style }
  | { readonly type: "fields"; readonly name: string; readonly fields: Intl.DateTimeFormatOptions }
  | { readonly type: "plural"; readonly name: string; readonly rules: Intl.PluralRuleType; readonly branches: Branches }
  | { readonly type: "select"; readonly name: string; readonly branches: Branches };

type Branches = ReadonlyMap<string, readonly Node[]>;

const MAX_DEPTH = 16;
const MAX_EXACT = 9_007_199_254_740_991n;
const NAME = /^[a-z][a-z0-9_]{0,63}$/;
const PLURAL_SELECTOR = /^(=\d+|zero|one|two|few|many|other)$/;

function refuse(reason: string): never {
  throw new MessageFormatError(reason);
}

const CLOCK: Intl.DateTimeFormatOptions = { hour: "numeric", minute: "numeric", second: "numeric" };
const ZONED_CLOCK: Intl.DateTimeFormatOptions = { ...CLOCK, timeZoneName: "short" };

/** The fields each style names outside `strict` mode: the default formats of `intl-messageformat`. */
const STYLES: Readonly<Record<"date" | "time", Readonly<Record<Style, Intl.DateTimeFormatOptions>>>> = {
  date: {
    short: { month: "numeric", day: "numeric", year: "2-digit" },
    medium: { month: "short", day: "numeric", year: "numeric" },
    long: { month: "long", day: "numeric", year: "numeric" },
    full: { weekday: "long", month: "long", day: "numeric", year: "numeric" },
  },
  time: { short: { hour: "numeric", minute: "numeric" }, medium: CLOCK, long: ZONED_CLOCK, full: ZONED_CLOCK },
};

const SIZE = ["numeric", "2-digit"] as const;
const TEXT = ["short", "short", "short", "long", "narrow"] as const;

/** The option each skeleton letter sets, by the length of its run. */
const FIELDS: Readonly<Record<string, readonly [keyof Intl.DateTimeFormatOptions, readonly string[]]>> = {
  G: ["era", TEXT],
  y: ["year", ["numeric", "2-digit", "numeric", "numeric"]],
  M: ["month", [...SIZE, "short", "long", "narrow"]],
  d: ["day", SIZE],
  E: ["weekday", TEXT],
  j: ["hour", SIZE],
  h: ["hour", SIZE],
  H: ["hour", SIZE],
  m: ["minute", SIZE],
  s: ["second", SIZE],
  z: ["timeZoneName", ["short", "short", "short", "long"]],
};

function fieldsOf(skeleton: string): Intl.DateTimeFormatOptions {
  const found: Record<string, string> = {};
  for (const [run, letter] of skeleton.matchAll(/(.)\1*/g)) {
    const [option, widths] = FIELDS[letter!] ?? refuse(`unsupported skeleton field ${letter}`);
    const width = widths[run.length - 1];
    if (width === undefined || option in found) refuse(`unsupported skeleton ${skeleton}`);
    found[option] = width;
    if (letter === "h") found.hourCycle = "h12";
    if (letter === "H") found.hourCycle = "h23";
  }
  if (skeleton === "") refuse("empty skeleton");
  return found as Intl.DateTimeFormatOptions;
}

function parse(pattern: string, strict: boolean): readonly Node[] {
  const chars = [...pattern];
  let pos = 0;

  const word = (stop: RegExp): string => {
    const start = pos;
    while (pos < chars.length && !stop.test(chars[pos]!)) pos += 1;
    return chars.slice(start, pos).join("");
  };
  const skipSpace = (): void => {
    while (pos < chars.length && /\s/.test(chars[pos]!)) pos += 1;
  };
  const eat = (wanted: string): void => {
    if (chars[pos] !== wanted) refuse(`expected ${wanted} at ${pos}`);
    pos += 1;
  };

  /** A quoted run starting at the apostrophe under `pos`; an unclosed one runs to the end. */
  const quoted = (): string => {
    let text = "";
    pos += 1;
    while (pos < chars.length) {
      const c = chars[pos]!;
      pos += 1;
      if (c !== "'") {
        text += c;
      } else if (chars[pos] === "'") {
        text += "'";
        pos += 1;
      } else {
        break;
      }
    }
    return text;
  };

  const nodes = (depth: number, nested: boolean, inPlural: boolean): Node[] => {
    if (depth > MAX_DEPTH) refuse("nesting too deep");
    const out: Node[] = [];
    let text = "";
    const flush = (): void => {
      if (text !== "") out.push({ type: "text", text });
      text = "";
    };
    while (pos < chars.length && !(nested && chars[pos] === "}")) {
      const c = chars[pos]!;
      const next = chars[pos + 1];
      if (c === "}") {
        refuse(`unbalanced brace at ${pos}`);
      } else if (c === "{") {
        flush();
        out.push(placeholder(depth));
      } else if (c === "#" && inPlural) {
        flush();
        out.push({ type: "pound" });
        pos += 1;
      } else if (c === "'" && next === "'") {
        text += "'";
        pos += 2;
      } else if (c === "'" && (next === "{" || next === "}" || (next === "#" && inPlural))) {
        text += quoted();
      } else {
        text += c;
        pos += 1;
      }
    }
    if (nested && pos >= chars.length) refuse("unbalanced braces");
    flush();
    return out;
  };

  const dated = (type: "date" | "time", name: string): Node => {
    if (!strict && chars[pos] === "}") {
      pos += 1;
      return { type: "fields", name, fields: type === "date" ? {} : CLOCK };
    }
    eat(",");
    skipSpace();
    const found = word(/[\s},]/);
    skipSpace();
    eat("}");
    if (!strict && found.startsWith("::")) return { type: "fields", name, fields: fieldsOf(found.slice(2)) };
    return { type, name, style: styleOf(found) };
  };

  const styleOf = (found: string): Style => {
    if (found === "short" || found === "medium" || found === "long" || found === "full") return found;
    return refuse(`unsupported style ${found}`);
  };

  const branches = (depth: number, plural: boolean): Branches => {
    eat(",");
    const found = new Map<string, readonly Node[]>();
    for (;;) {
      skipSpace();
      if (chars[pos] === "}") break;
      const selector = word(/[\s{}]/);
      if (selector === "") refuse(`missing selector at ${pos}`);
      if (plural && !(PLURAL_SELECTOR.test(selector) && (selector[0] !== "=" || BigInt(selector.slice(1)) <= MAX_EXACT))) {
        refuse(`invalid selector ${selector}`);
      }
      skipSpace();
      eat("{");
      const body = nodes(depth + 1, true, plural);
      eat("}");
      if (found.has(selector)) refuse(`duplicate selector ${selector}`);
      found.set(selector, body);
    }
    pos += 1;
    if (!found.has("other")) refuse("missing other branch");
    return found;
  };

  const placeholder = (depth: number): Node => {
    pos += 1;
    skipSpace();
    const name = word(/[^A-Za-z0-9_]/);
    if (!NAME.test(name)) refuse(`invalid argument name at ${pos}`);
    skipSpace();
    if (chars[pos] === "}") {
      pos += 1;
      return { type: "argument", name };
    }
    eat(",");
    skipSpace();
    const type = word(/[^A-Za-z]/);
    skipSpace();
    switch (type) {
      case "number": {
        let percent = false;
        if (chars[pos] === ",") {
          pos += 1;
          skipSpace();
          if (word(/[\s},]/) !== "percent") refuse("unsupported number style");
          percent = true;
          skipSpace();
        }
        eat("}");
        return { type, name, percent };
      }
      case "date":
      case "time":
        return dated(type, name);
      case "plural":
        return { type, name, rules: "cardinal", branches: branches(depth, true) };
      case "selectordinal":
        if (strict) break;
        return { type: "plural", name, rules: "ordinal", branches: branches(depth, true) };
      case "select":
        return { type, name, branches: branches(depth, false) };
    }
    return refuse(`unsupported placeholder type ${type}`);
  };

  return nodes(0, false, false);
}

function read(values: Readonly<Record<string, unknown>>, name: string): unknown {
  return Object.prototype.hasOwnProperty.call(values, name) ? values[name] : refuse(`missing argument ${name}`);
}

function numberOf(values: Readonly<Record<string, unknown>>, name: string): number | bigint {
  const value = read(values, name);
  return typeof value === "number" || typeof value === "bigint" ? value : refuse(`argument ${name} is not a number`);
}

function textOf(values: Readonly<Record<string, unknown>>, name: string, strict: boolean): string {
  const value = read(values, name);
  if (typeof value === "string") return value;
  if (!strict && (typeof value === "number" || typeof value === "bigint")) return String(value);
  return refuse(`argument ${name} is not a string`);
}

/** The plural category of the value; integers past 2^53 keep the residues the rules read. */
function categoryOf(rules: Intl.PluralRules, value: number | bigint): string {
  if (typeof value === "number") return rules.select(value);
  const magnitude = value < 0n ? -value : value;
  return rules.select(magnitude <= MAX_EXACT ? Number(magnitude) : 1_000_000_000 + Number(magnitude % 1_000_000n));
}

function exactly(selector: string, value: number | bigint): boolean {
  const wanted = BigInt(selector.slice(1));
  return typeof value === "bigint" ? value === wanted : value === Number(wanted);
}

/**
 * Formats `pattern` for `locale` with `values`.
 *
 * @throws {@link MessageFormatError} for a pattern outside the subset, a missing
 * argument or a value its placeholder does not take; the `RangeError` of `Intl`
 * for an unknown time zone or a date it cannot represent.
 */
export function formatMessage(
  pattern: string,
  locale: string,
  values: Readonly<Record<string, unknown>>,
  options: FormatMessageOptions = {},
): string {
  const { timeZone = "UTC", pluralLocale = locale, strict = false } = options;
  const number = (value: number | bigint, percent = false): string =>
    new Intl.NumberFormat(locale, percent ? { style: "percent" } : {}).format(value);

  const render = (nodes: readonly Node[], pound: number | bigint | undefined): string =>
    nodes
      .map((node): string => {
        switch (node.type) {
          case "text":
            return node.text;
          case "pound":
            return pound === undefined ? "#" : number(pound);
          case "argument":
            return textOf(values, node.name, strict);
          case "number":
            return number(numberOf(values, node.name), node.percent);
          case "date":
          case "time": {
            if (strict && node.type === "time" && (node.style === "long" || node.style === "full")) {
              return refuse(`unsupported time style ${node.style}`);
            }
            const value = read(values, node.name);
            if (!(value instanceof Date) && (strict || typeof value !== "number")) {
              return refuse(`argument ${node.name} is not a date`);
            }
            const preset = node.type === "date" ? { dateStyle: node.style } : { timeStyle: node.style };
            const fields = strict ? preset : STYLES[node.type][node.style];
            return new Intl.DateTimeFormat(locale, { ...fields, timeZone }).format(value);
          }
          case "fields": {
            const value = read(values, node.name);
            if (!(value instanceof Date)) return refuse(`argument ${node.name} is not a date`);
            return new Intl.DateTimeFormat(locale, { ...node.fields, timeZone }).format(value);
          }
          case "select":
            return render(
              node.branches.get(textOf(values, node.name, strict)) ?? node.branches.get("other")!,
              undefined,
            );
          case "plural": {
            const value = numberOf(values, node.name);
            const exact = [...node.branches.keys()].find((key) => key.startsWith("=") && exactly(key, value));
            const key = exact ?? categoryOf(new Intl.PluralRules(pluralLocale, { type: node.rules }), value);
            return render(node.branches.get(key) ?? node.branches.get("other")!, value);
          }
        }
      })
      .join("");

  return render(parse(pattern, strict), undefined);
}
