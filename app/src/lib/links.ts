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
const LABEL = String.raw`[\p{L}\p{N}](?:[\p{L}\p{N}\p{M}\-]*[\p{L}\p{N}\p{M}])?`;
const NAME = new RegExp(`${LABEL}(?:${DOT}${LABEL})+`, "gu");
/** Endings of files that no web address has. */
const FILES = /^(?:c?js|mjs|[jt]sx?|json|svelte|vue|css|html?|txt|lock|toml|ya?ml|xml|sql|java|go|rb|php|c|h|cs|cpp|hpp|svg|png|jpe?g|gif|pdf|log|csv|ini|cfg|exe)$/i;
/** Endings that both have. After a folder they are files. */
const EITHER = /^(?:md|rs|py|sh|pl|zip|mov)$/i;

/** Whether a text reads as a web address, to someone who looks at it quickly. */
function likeAddress(text: string): boolean {
  if (/:\/\/|\bwww\b|\p{L}:\d{2,5}(?!\d)/iu.test(text)) return true;
  return [...text.matchAll(NAME)].some((m) => {
    const last = m[0].split(new RegExp(DOT)).at(-1)!.trim();
    if (/^\d+$/.test(last)) return /^\d+(\.\d+){3}$/.test(m[0]);
    if (!/^\p{L}/u.test(last) || last.length < 2 || FILES.test(last)) return false;
    return !(EITHER.test(last) && /[\\/]$/.test(text.slice(0, m.index)));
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
