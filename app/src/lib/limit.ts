import type { Json, Limit } from "./types";

/** When a limit opens, by the clock and calendar where the user is: "at 15:00", "tomorrow at 03:00", "Monday 28 Dec at 03:00". */
export function opens(at: number, now = Date.now()): string {
  const then = new Date(at);
  const clock = `at ${then.toLocaleTimeString("en-GB", { hour: "2-digit", minute: "2-digit" })}`;
  // Days are counted on the calendar. One of them has 23 hours and another 25.
  const day = new Date(now);
  if (then.toDateString() === day.toDateString()) return clock;
  day.setDate(day.getDate() + 1);
  if (then.toDateString() === day.toDateString()) return `tomorrow ${clock}`;
  return `${then.toLocaleDateString("en-GB", { weekday: "long", day: "numeric", month: "short" }).replace(",", "")} ${clock}`;
}

const NAMES: Record<string, string> = { five_hour: "5-hour ", seven_day: "weekly ", seven_day_opus: "weekly Opus ", seven_day_sonnet: "weekly Sonnet " };
/** "weekly Claude limit". One that Styr does not know is not guessed at. */
const named = (which: unknown) => `${NAMES[String(which)] ?? ""}Claude limit`;

/** The line under the list: a limit that is reached, or close by Claude Code's own warning. */
export function warning(l: Json, now = Date.now()): string {
  if (!l?.resetsAt || l.resetsAt * 1000 < now) return "";
  const back = `Resets ${opens(l.resetsAt * 1000, now)}.`;
  if (l.status === "rejected") return `You reached your ${named(l.rateLimitType)}. ${back}`;
  if (l.status !== "allowed_warning") return "";
  const used = typeof l.utilization === "number" ? `${Math.round(l.utilization * 100)}% of your ${named(l.rateLimitType)} used.` : `You are close to your ${named(l.rateLimitType)}.`;
  return `${used} ${back}`;
}

/** What to say about a thread that the limit stopped, and the one thing the button under it does. */
export function stopped(l: Limit, now = Date.now()): { text: string; can: "wait" | "cancel" | "again" | null } {
  const open = l.at !== null && l.at <= now;
  const unsure = l.unsure ? " Claude Code has not said if that could use paid extra usage." : "";
  if (l.wait && l.at !== null) {
    return { text: open ? "The usage limit should be open. Styr will continue this thread soon." : `Styr will continue this thread when the usage limit opens ${opens(l.at, now)}.${unsure}`, can: "cancel" };
  }
  const reached = `You reached your ${named(l.which)}.`;
  const when = l.at === null ? "Claude Code did not say when it opens." : open ? "It should be open again." : `It opens ${opens(l.at, now)}.`;
  if (l.paid) return { text: `${reached} ${when}${open ? "" : " Continuing now may use paid extra usage."}`, can: "again" };
  if (l.question) return { text: `${reached} ${when} The agent asked something, so Styr leaves the answer to you.`, can: null };
  if (l.at === null || open) return { text: `${reached} ${when}`, can: "again" };
  return { text: `${reached} ${when} Styr can continue this thread then.${unsure}`, can: "wait" };
}

/** The same in a few words, for the list and a notification. */
export function brief(l: Limit, now = Date.now()): string {
  if (l.at === null) return "Usage limit reached";
  if (l.at <= now) return l.wait ? "Continues soon" : "Limit should be open";
  return `${l.wait ? "Continues" : "Limit opens"} ${opens(l.at, now)}`;
}
