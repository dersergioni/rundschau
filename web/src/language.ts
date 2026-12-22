import { DE } from "./words/de.js";
import { FR } from "./words/fr.js";
import { Phrase, RU } from "./words/ru.js";

/** The languages of the interface, each by its own name. The code is written in English, and its phrases are their own English. */
export const LANGUAGES = { en: "English", de: "Deutsch", fr: "Français", ru: "Русский" };

export type Language = keyof typeof LANGUAGES;

const WORDS: Record<Exclude<Language, "en">, Record<Phrase, string>> = { de: DE, fr: FR, ru: RU };

/** How dates and times are written in each language. */
const LOCALES: Record<Language, string> = { en: "en-GB", de: "de-DE", fr: "fr-FR", ru: "ru-RU" };

const isLanguage = (code: string | null): code is Language => code !== null && Object.hasOwn(LANGUAGES, code);

/**
 * The language that this device has chosen, else the first of the browser's
 * languages that the interface has, else English. The rules of the page are
 * tested without a browser, in English.
 */
function chosen(): Language {
  if (typeof document === "undefined") return "en";
  const kept = localStorage.getItem("language");
  if (isLanguage(kept)) return kept;
  const asked = navigator.languages.map((tag) => tag.slice(0, 2).toLowerCase());
  return asked.find(isLanguage) ?? "en";
}

export const language = chosen();

export const locale = LOCALES[language];

/** Keeps the language for this device, and loads the page again in it. */
export function choose(to: Language): void {
  localStorage.setItem("language", to);
  location.reload();
}

/** A phrase in the language of the interface, with the values in the places named in it, as "{name}". */
export function say(phrase: Phrase, values: Record<string, string | number> = {}): string {
  const text = language === "en" ? phrase : WORDS[language][phrase];
  return text.replace(/\{(\w+)\}/g, (place, name: string) => String(values[name] ?? place));
}

/** A text from elsewhere, as the reason that the server gives for a failure: in the language of the interface when it is a phrase of it, else as it came. */
export function sayIfKnown(text: string): string {
  return language !== "en" && Object.hasOwn(RU, text) ? WORDS[language][text as Phrase] : text;
}
