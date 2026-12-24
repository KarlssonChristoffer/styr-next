const PREFIX = "draft:";
/** What is written but not sent, per thread. Survives closing the window. */
export const drafts = $state<Record<string, string>>(
  Object.fromEntries(Object.keys(localStorage).filter((k) => k.startsWith(PREFIX)).map((k) => [k.slice(PREFIX.length), localStorage[k]])),
);

export function keep(id: string, text: string) {
  if (text) {
    drafts[id] = text;
    localStorage.setItem(PREFIX + id, text);
  } else {
    delete drafts[id];
    localStorage.removeItem(PREFIX + id);
  }
}
