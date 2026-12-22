import { element } from "./dom.js";
import { LANGUAGES, Language, choose, language, say } from "./language.js";

/** The flag of each language, drawn 60 by 40. English has that of the United Kingdom, whose way of writing dates the page follows. */
const FLAGS: Record<Language, string> = {
  en:
    '<path fill="#012169" d="M0 0h60v40H0z" />' +
    '<path stroke="#fff" stroke-width="8" d="M0 0l60 40M60 0L0 40" />' +
    '<path stroke="#c8102e" stroke-width="3" d="M0 0l60 40M60 0L0 40" />' +
    '<path stroke="#fff" stroke-width="12" d="M30 0v40M0 20h60" />' +
    '<path stroke="#c8102e" stroke-width="7" d="M30 0v40M0 20h60" />',
  de: '<path fill="#000" d="M0 0h60v14H0z" /><path fill="#d00" d="M0 13h60v14H0z" /><path fill="#ffce00" d="M0 26h60v14H0z" />',
  fr: '<path fill="#002395" d="M0 0h21v40H0z" /><path fill="#fff" d="M20 0h21v40H20z" /><path fill="#ed2939" d="M40 0h20v40H40z" />',
  ru: '<path fill="#fff" d="M0 0h60v14H0z" /><path fill="#0039a6" d="M0 13h60v14H0z" /><path fill="#d52b1e" d="M0 26h60v14H0z" />',
};

const flag = (code: Language) => `<svg class="flag" viewBox="0 0 60 40" aria-hidden="true">${FLAGS[code]}</svg>`;

/**
 * Makes the button beside that of the theme show the flag of the language of
 * the interface, and open the list of the languages above it, each with its
 * flag and its own name. A choice holds for this device.
 */
export function startFlags(button: HTMLButtonElement, list: HTMLElement): void {
  button.innerHTML = flag(language);
  button.ariaLabel = say("Language: {name}", { name: LANGUAGES[language] });
  button.title = button.ariaLabel;
  list.ariaLabel = say("Language");
  for (const [code, name] of Object.entries(LANGUAGES) as [Language, string][]) {
    const choice = element("button");
    choice.type = "button";
    choice.lang = code;
    choice.innerHTML = flag(code);
    choice.append(name);
    if (code === language) choice.setAttribute("aria-current", "true");
    choice.onclick = () => (code === language ? list.hidePopover() : choose(code));
    list.append(choice);
  }
  list.addEventListener("beforetoggle", (e) => {
    if ((e as ToggleEvent).newState !== "open") return;
    const box = button.getBoundingClientRect();
    list.style.left = `${box.left}px`;
    list.style.bottom = `${innerHeight - box.top + 4}px`;
  });
}
