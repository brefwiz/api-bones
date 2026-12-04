// SPDX-License-Identifier: MIT
import { IntlMessageFormat } from "intl-messageformat";
import type { BonesError, Violation } from "./errors.js";

/** What {@link FormatErrorBinding.resolve_error} answers: the patterns of the first catalog key that resolves, in the locale Rust negotiated. */
export interface Resolved {
  readonly tag: string;
  /** The locale whose number, date and time data formats the patterns. */
  readonly formatTag: string;
  /** The locale whose plural rules select the patterns' branches. */
  readonly pluralTag: string;
  readonly titlePattern: string;
  readonly hintPattern?: string;
  readonly args: Readonly<Record<string, unknown>>;
}

/** The identity fields of a refusal or of one of its violations, the only input that crosses the binding. */
export interface ResolveInput {
  readonly code: string;
  readonly emitter: string;
  readonly platform: string;
  readonly args: Readonly<Record<string, unknown>>;
  /** Present exactly for a violation: the rule that failed, empty when it names none. */
  readonly rule?: string;
}

/** The wasm export {@link makeErrorFormatter} binds to. It throws the string `locale_not_loaded` when the negotiated locale's chunk is not registered. */
export interface FormatErrorBinding {
  resolve_error(error: ResolveInput, locale: string): Resolved;
}

/** What {@link formatError} reads of an error, or one violation of it. */
export type FormattableError = Pick<BonesError, "emitter" | "code" | "platform" | "args"> | Violation;

function identityOf(error: FormattableError): ResolveInput {
  const args = { ...error.args };
  if ("rule" in error) return { code: "", emitter: "", platform: "", rule: error.rule, args };
  return { code: error.code, emitter: error.emitter, platform: error.platform, args };
}

/** What a caller may pin when formatting. */
export interface FormatErrorOptions {
  /** The IANA time zone dates and times render in. Defaults to `UTC`. */
  readonly timeZone?: string;
}

/** The option or the locale state refuses the call: an unknown time zone, or a locale whose catalog chunk is not loaded. */
export class FormatErrorOptionError extends Error {
  override name = "FormatErrorOptionError";
  readonly rule: "unknown_time_zone" | "locale_not_loaded";

  constructor(rule: "unknown_time_zone" | "locale_not_loaded" = "unknown_time_zone") {
    super(`option refused: ${rule}`);
    this.rule = rule;
  }
}

/** A formatted error: the text and, when its catalog has one, the longer hint. */
export interface FormattedError {
  readonly text: string;
  readonly hint?: string;
}

function checkTimeZone(timeZone: string): void {
  if (timeZone === "" || timeZone.startsWith("+") || timeZone.startsWith("-")) throw new FormatErrorOptionError();
  try {
    Intl.DateTimeFormat("en", { timeZone });
  } catch {
    throw new FormatErrorOptionError();
  }
}

/**
 * Binds `formatError` to a package's wasm module. Rust negotiates the locale, walks the key chain and checks the arguments; this only formats the patterns it answers with `intl-messageformat`. No locale rule, key chain or catalog text lives here.
 */
export function makeErrorFormatter(
  binding: FormatErrorBinding,
): (error: FormattableError, locale: string, options?: FormatErrorOptions) => FormattedError {
  return (error, locale, options = {}) => {
    const timeZone = options.timeZone ?? "UTC";
    checkTimeZone(timeZone);
    let resolved: Resolved;
    try {
      resolved = binding.resolve_error(identityOf(error), locale);
    } catch (refused) {
      if (refused === "locale_not_loaded") throw new FormatErrorOptionError("locale_not_loaded");
      throw refused;
    }
    const render = (pattern: string | undefined): string | undefined => {
      if (pattern === undefined || pattern === "") return undefined;
      try {
        const format = new IntlMessageFormat(pattern, resolved.formatTag, undefined, {
          formatters: {
            // The message-format option type admits `trailingZeroDisplay` values newer than this build's lib typing; the runtime honors them.
            getNumberFormat: (l, o) => new Intl.NumberFormat(l, o as Intl.NumberFormatOptions | undefined),
            getPluralRules: (_, o) => new Intl.PluralRules(resolved.pluralTag, o),
            getDateTimeFormat: (l, o) => new Intl.DateTimeFormat(l, { ...o, timeZone }),
          },
        });
        return String(format.format({ ...error.args }));
      } catch {
        return undefined;
      }
    };
    const text = render(resolved.titlePattern) ?? "";
    const hint = render(resolved.hintPattern);
    return hint === undefined ? { text } : { text, hint };
  };
}
