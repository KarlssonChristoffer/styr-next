import { afterEach, expect, test } from "vitest";
import { brief, opens, stopped, warning } from "./limit";
import type { Limit, Thread } from "./types";
import { asksUser, plain, shelf, status } from "./words";

declare const process: { env: Record<string, string | undefined> };
const zone = process.env.TZ;
afterEach(() => {
  if (zone === undefined) delete process.env.TZ;
  else process.env.TZ = zone;
});
const utc = (text: string) => Date.parse(`${text}Z`);
const limit = (more: Partial<Limit> = {}): Limit => ({ at: null, which: "five_hour", paid: false, wait: false, rounds: 0, held: [], ...more });

test.each([
  ["Europe/Stockholm", "2026-12-24T10:00", "2026-12-24T14:00", "at 15:00"],
  ["Europe/Stockholm", "2026-12-24T10:00", "2026-12-24T23:30", "tomorrow at 00:30"],
  ["America/New_York", "2026-12-24T10:00", "2026-12-24T23:30", "at 18:30"],
  ["Asia/Kolkata", "2026-12-24T10:00", "2026-12-24T14:00", "at 19:30"],
  ["Pacific/Kiritimati", "2026-12-24T09:00", "2026-12-24T14:00", "tomorrow at 04:00"],
  // The clock is set back at 03:00 on 25 October, so that day has 25 hours, and forward at 02:00 on 28 March, which has 23.
  ["Europe/Stockholm", "2026-10-24T22:30", "2026-10-25T22:45", "at 23:45"],
  ["Europe/Stockholm", "2026-10-24T22:30", "2026-10-25T23:15", "tomorrow at 00:15"],
  ["Europe/Stockholm", "2027-03-27T22:30", "2027-03-27T23:15", "tomorrow at 00:15"],
  ["Europe/Stockholm", "2027-03-27T23:30", "2027-03-28T01:00", "at 03:00"],
  ["Europe/Stockholm", "2027-03-27T23:30", "2027-03-28T22:15", "tomorrow at 00:15"],
  ["Europe/Stockholm", "2026-12-31T10:00", "2027-01-01T10:00", "tomorrow at 11:00"],
])("in %s at %s, %s is %s", (tz, now, at, said) => {
  process.env.TZ = tz;
  expect(opens(utc(at), utc(now))).toBe(said);
});

test("a day further away has its name and date", () => {
  process.env.TZ = "Europe/Stockholm";
  expect(opens(utc("2026-12-28T02:00"), utc("2026-12-24T10:00"))).toMatch(/^Monday 28 Dec\w* at 03:00$/);
  // The same weekday next week is not today.
  expect(opens(utc("2026-12-31T10:00"), utc("2026-12-24T10:00"))).toMatch(/^Thursday 31 Dec\w* at 11:00$/);
});

test("the line under the list repeats only what Claude Code warns about", () => {
  const noon = new Date(2026, 11, 24, 12).getTime();
  const resetsAt = noon / 1000 + 3600;
  expect(warning(null)).toBe("");
  expect(warning({ status: "allowed", utilization: 0.99, resetsAt, rateLimitType: "five_hour" }, noon)).toBe("");
  expect(warning({ status: "allowed_warning", utilization: 0.8, resetsAt, rateLimitType: "five_hour" }, noon)).toBe("80% of your 5-hour Claude limit used. Resets at 13:00.");
  expect(warning({ status: "allowed_warning", resetsAt, rateLimitType: "seven_day_opus" }, noon)).toBe("You are close to your weekly Opus Claude limit. Resets at 13:00.");
  expect(warning({ status: "rejected", resetsAt, rateLimitType: "seven_day" }, noon)).toBe("You reached your weekly Claude limit. Resets at 13:00.");
  expect(warning({ status: "rejected", resetsAt, rateLimitType: "something_new" }, noon)).toBe("You reached your Claude limit. Resets at 13:00.");
  expect(warning({ status: "rejected", resetsAt, rateLimitType: "seven_day" }, noon + 3_600_001)).toBe("");
});

test("waiting is only offered for a time that is known and ahead, and never for paid usage", () => {
  const now = new Date(2026, 11, 24, 12).getTime();
  const at = now + 3_600_000;
  expect(stopped(limit({ at }), now)).toEqual({ text: "You reached your 5-hour Claude limit. It opens at 13:00. Styr can continue this thread then.", can: "wait" });
  expect(stopped(limit(), now)).toEqual({ text: "You reached your 5-hour Claude limit. Claude Code did not say when it opens.", can: "again" });
  expect(stopped(limit({ at }), at)).toEqual({ text: "You reached your 5-hour Claude limit. It should be open again.", can: "again" });
  expect(stopped(limit({ at, paid: true }), now)).toEqual({ text: "You reached your 5-hour Claude limit. It opens at 13:00. Continuing now may use paid extra usage.", can: "again" });
  expect(stopped(limit({ at, wait: true }), now)).toEqual({ text: "Styr will continue this thread when the usage limit opens at 13:00.", can: "cancel" });
  expect(stopped(limit({ at, question: true }), now).can).toBeNull();
  const unsure = "Claude Code has not said if that could use paid extra usage.";
  expect([{}, { wait: true }].map((more) => stopped(limit({ at, unsure: true, ...more }), now).text)).toEqual([expect.stringContaining(unsure), expect.stringContaining(unsure)]);
  expect(stopped(limit({ at, wait: true }), at).can).toBe("cancel");
  expect([limit(), limit({ at }), limit({ at, wait: true })].map((l) => brief(l, now))).toEqual(["Usage limit reached", "Limit opens at 13:00", "Continues at 13:00"]);
});

test("a thread that waits does not ask for the user", () => {
  const at = Date.now() + 60_000;
  const thread = (more: object) => ({ state: "failed", error: "You've hit your session limit · resets 3:45pm", unread: false, archived: false, pr: null, ...more }) as Thread;
  const waits = thread({ limit: limit({ at, wait: true }), unsent: 2 });
  expect([shelf(waits), asksUser(waits)]).toEqual(["working", false]);
  expect(status(waits)).toMatch(/^Continues /);
  const reached = thread({ limit: limit({ at }) });
  expect(shelf(reached)).toBe("you");
  expect(status(reached)).toMatch(/^Limit opens /);
  // A question from something in the background still comes first.
  expect(shelf(thread({ state: "needs_you", limit: limit({ at, wait: true }) }))).toBe("you");
  expect(shelf(thread({ archived: true, limit: limit({ at, wait: true }) }))).toBe("done");
  // An older server says nothing about it.
  expect(status(thread({}))).toBe("Usage limit reached");
  expect(plain("You've reached your Opus limit")).toBe("You reached your Claude usage limit.");
});
