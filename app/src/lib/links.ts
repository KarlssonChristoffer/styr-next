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

/** Something between two letters or digits that could make them an address: any sign but those found inside words. */
const LIKE = /[\p{L}\p{N}][^\p{L}\p{N}\p{M}\s'’\-_/&+]+[\p{L}\p{N}]/u;

/** What to show beside a link whose text reads as an address, unless it is the very address that opens. `to` comes from `address`. */
export function destination(text: string, to: string): string | null {
  if (!/^https?:/.test(to)) return null;
  const said = text.trim();
  if (!LIKE.test(bare(said).normalize("NFKC"))) return null;
  const url = new URL(to);
  // A name before the host or letters that only look like others make even the right address mislead.
  const plain = !url.username && !url.password && !/(^|\.)xn--/.test(url.hostname);
  if (plain && (address(said) === to || (!/^https?:/i.test(said) && [`https://${said}`, `http://${said}`].some((s) => address(s) === to)))) return null;
  // The host is what matters. More is only needed when the text names it too.
  if (!said.toLowerCase().includes(url.host)) return url.host;
  const short = url.host + (url.pathname === "/" ? "" : url.pathname) + url.search + url.hash;
  return short.length > LONGEST ? short.slice(0, LONGEST) + "…" : short;
}
