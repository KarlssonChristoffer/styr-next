import type { Talk } from "./talk";
import type { Item } from "./types";

/** Only a reply still being written changes in place. Everything else is replaced whole, so its fields need no watching. */
function growing(item: Item): Item {
  if (item.kind !== "text" || item.done) return item;
  const watched = $state(item);
  return watched;
}

/**
 * A thread's items as the window shows them. Watching every field of every item made each new one cost more the longer
 * the thread was. The list itself is new after each change to it, but not after a new word.
 */
export function live(talk: Talk): Talk {
  let rev = $state(talk.rev);
  let items = $state.raw(talk.items.map(growing));
  return {
    get rev() { return rev; },
    set rev(to) { rev = to; },
    get items() { return items; },
    set items(to) { items = to.map(growing); },
  };
}
