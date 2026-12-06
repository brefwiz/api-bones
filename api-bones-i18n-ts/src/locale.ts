// SPDX-License-Identifier: MIT
/**
 * The platform locale registry: the constants alone. A leaf module of its own,
 * so a bundle that only reads the platform set carries none of the negotiation
 * (`negotiate.ts`). The Rust counterpart is `src/locale.rs` of the
 * `api-bones-i18n` crate, and both answer the same shared fixtures.
 */

// The committed copy of the platform locale registry.

export const DEFAULT_LOCALE = "en";
export const PLATFORM_LOCALES: readonly string[] = [
  "en", "fr", "de", "es", "it", "pt-BR", "nl", "sv", "da", "fi", "nb", "pl", "cs", "sk", "sl",
  "hr", "hu", "ro", "bg", "el", "et", "lv", "lt", "tr", "ja", "ko", "zh-Hans", "he", "ar",
];
export const LOCALE_ALIASES: Readonly<Record<string, string>> = {
  no: "nb",
  nn: "nb",
  iw: "he",
  pt: "pt-BR",
  zh: "zh-Hans",
  "zh-cn": "zh-Hans",
  "zh-sg": "zh-Hans",
};
