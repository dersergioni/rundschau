import type { Panel } from "./api.js";
import type { Scope } from "./router.js";

type Sources = Panel["sources"];

/** The sources among which a timeline lets the reader choose: those of its folder that carry its tag. The timeline of one source has none. */
export function sourcesIn({ folder, tag, source }: Scope, sources: Sources): Sources {
  if (source !== null) return [];
  return sources.filter((s) => (folder === null || s.folder_id === folder) && (tag === null || s.tags.includes(tag)));
}

/** The words of a text in small letters, without the marks above and below the letters. */
const wordsOf = (text: string) =>
  text
    .normalize("NFD")
    .replace(/\p{M}/gu, "")
    .toLowerCase()
    .split(/[^\p{L}\p{N}]+/u)
    .filter((word) => word !== "");

/** The sources whose names have every word that the reader has typed, each found by its beginning. */
export function named(typed: string, sources: Sources): Sources {
  const sought = wordsOf(typed);
  if (sought.length === 0) return [];
  return sources.filter((s) => {
    const own = wordsOf(s.title);
    return sought.every((word) => own.some((one) => one.startsWith(word)));
  });
}
