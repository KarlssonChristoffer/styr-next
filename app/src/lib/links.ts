import { bare } from "./shown";

const LONGEST = 80;

/** A link's address as it will be opened, or as written when it is none. */
export function address(href: string): string {
  try {
    return new URL(href).href;
  } catch {
    return href;
  }
}

// Dots, and the signs that pass for one.
const DOT = String.raw`[.\u00b7\u0589\u06d4\u0701\u2022\u2027\u2219\u22c5\u3002\ua4f8]`;
const DOTS = new RegExp(DOT, "u");
/** What cannot be in the name of a host. One at a time, since a run of letters can be as long as the agent likes. */
const APART = /[^\p{L}\p{N}\p{M}\-.\u00b7\u0589\u06d4\u0701\u2022\u2027\u2219\u22c5\u3002\ua4f8]/u;
/** Endings of files that no web address has. */
const FILES = /^(?:c?js|mjs|[jt]sx?|json|svelte|vue|css|html?|txt|lock|toml|ya?ml|xml|sql|java|go|rb|php|c|h|cs|cpp|hpp|svg|png|jpe?g|gif|pdf|log|csv|ini|cfg|exe)$/i;
/** Endings that both have. After a folder they are files. */
const EITHER = /^(?:md|rs|py|sh|pl|zip|mov)$/i;

/** Whether a text reads as a web address, to someone who looks at it quickly. */
function likeAddress(text: string): boolean {
  if (/:\/\/|\bwww\b|\p{L}:\d{2,5}(?!\d)/iu.test(text)) return true;
  let at = 0;
  return text.split(APART).some((run) => {
    const before = text[at - 1] ?? "";
    at += run.length + 1;
    // Between two dots with nothing there, one name ends and another begins.
    const names: string[][] = [[]];
    for (const label of run.split(DOTS)) {
      if (/[^-]/.test(label)) names.at(-1)!.push(label);
      else names.push([]);
    }
    return names.some((labels) => {
      while (labels.length && !/^[\p{L}\p{N}]/u.test(labels.at(-1)!)) labels.pop();
      if (labels.length < 2) return false;
      const last = labels.at(-1)!;
      if (/^\d+-*$/.test(last)) return labels.length === 4 && labels.every((l) => /^[-\p{M}]*\d+-*$/u.test(l));
      if (!/^\p{L}/u.test(last) || last.length < 2 || FILES.test(last)) return false;
      return !(EITHER.test(last) && /[\\/]/.test(before));
    });
  });
}

/** What to show beside a link whose text reads as an address, unless it is the very address that opens. `to` comes from `address`. */
export function destination(text: string, to: string): string | null {
  if (!/^https?:/.test(to)) return null;
  const said = text.trim();
  if (!likeAddress(bare(said).normalize("NFKC"))) return null;
  const url = new URL(to);
  // A name before the host or letters that only look like others make even the right address mislead.
  const plain = !url.username && !url.password && !/(^|\.)xn--/.test(url.hostname);
  if (plain && (address(said) === to || (!/^https?:/i.test(said) && [`https://${said}`, `http://${said}`].some((s) => address(s) === to)))) return null;
  // The host is what matters. More is only needed when the text names it too.
  if (!said.toLowerCase().includes(url.host)) return url.host;
  const short = url.host + (url.pathname === "/" ? "" : url.pathname) + url.search + url.hash;
  return short.length > LONGEST ? short.slice(0, LONGEST) + "…" : short;
}
