import type { Item, News } from "./types";

/** One thread's items as the window holds them, and the number of the last message in them. */
export interface Talk {
  rev: number;
  items: Item[];
}

/** Takes in one message. "gap" means one was missed, and the thread must be read again. */
export function take(talk: Talk, news: Extract<News, { thread: string }>): "ok" | "old" | "gap" {
  if (news.rev <= talk.rev) return "old";
  if (news.rev !== talk.rev + 1) return "gap";
  talk.rev = news.rev;
  if (news.t === "item") {
    const at = talk.items.findLastIndex((i) => i.id === news.item.id);
    // A new list, since the window follows the list and not each place in it.
    talk.items = at < 0 ? [...talk.items, news.item] : talk.items.with(at, news.item);
  } else if (news.t === "drop") {
    talk.items = talk.items.filter((i) => i.id !== news.id);
  } else if (news.t === "more") {
    const item = talk.items.findLast((i) => i.id === news.id);
    // Only a reply that is not done grows. The window does not follow the text of others, see live.svelte.ts.
    if (item?.kind === "text") item.text += news.text;
  }
  return "ok";
}
