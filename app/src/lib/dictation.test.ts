import { expect, test, vi } from "vitest";
import { Dictation, joined } from "./dictation.svelte";
import type { Hearing, SpeechSource } from "./speech";

function setup() {
  const log: string[] = [];
  const heard: Hearing[] = [];
  const source: SpeechSource = {
    works: true,
    start(on) {
      heard.push(on);
      log.push("start");
      return { stop: () => void log.push("stop"), cancel: () => void log.push("cancel") };
    },
  };
  const placed: string[] = [];
  const d = new Dictation(source);
  d.place = (words) => (placed.push(words), true);
  return { d, log, heard, placed };
}

test("the microphone is only said to be on once it is", () => {
  const { d, heard } = setup();
  expect(d.phase).toBe("ready");
  d.start();
  expect(d.phase).toBe("starting");
  heard[0].listening();
  expect(d.phase).toBe("listening");
});

test("stopping closes the microphone at once and still takes the last words", () => {
  const { d, log, heard, placed } = setup();
  d.start();
  heard[0].listening();
  heard[0].guess("hej");
  expect(d.guess).toBe("hej");
  d.stop();
  expect(log).toEqual(["start", "stop"]);
  expect(d.phase).toBe("working");
  expect(d.busy).toBe(true);
  heard[0].words("hej på dig");
  heard[0].done();
  expect(placed).toEqual(["hej på dig"]);
  expect([d.phase, d.guess, d.busy]).toEqual(["ready", "", false]);
});

test("stopping before the microphone opened leaves nothing that can open it", () => {
  const { d, log, heard } = setup();
  d.start();
  d.stop();
  expect(log).toEqual(["start", "cancel"]);
  heard[0].listening();
  expect(d.phase).toBe("ready");
});

test("a dropped take cannot write or change the state of the next one", () => {
  const { d, heard, placed } = setup();
  d.start();
  heard[0].listening();
  d.cancel();
  d.start();
  heard[0].words("late");
  heard[0].fail("failed");
  heard[0].done();
  expect(placed).toEqual([]);
  expect(d.phase).toBe("starting");
});

test.each(["failed", "no-microphone", "refused"] as const)("%s closes the recording and can be tried again", (why) => {
  const { d, log, heard, placed } = setup();
  d.start();
  heard[0].listening();
  heard[0].guess("half a sentence");
  heard[0].fail(why);
  expect(d.phase).toBe(why);
  expect(log).toEqual(["start", "cancel"]);
  // The guess was on the screen, and there is no better copy of it.
  expect(placed).toEqual(["half a sentence"]);
  d.start();
  expect(d.phase).toBe("starting");
});

test("a source that fails or throws while it starts leaves no recording behind", () => {
  const cancel = vi.fn();
  const d = new Dictation({ works: true, start: (on) => (on.fail("refused"), { stop() {}, cancel }) });
  d.start();
  expect(d.phase).toBe("refused");
  expect(cancel).toHaveBeenCalledOnce();
  const broken = new Dictation({ works: true, start: () => { throw new Error(); } });
  broken.start();
  expect(broken.phase).toBe("failed");
});

test("words that cannot be placed yet wait in order and hold back sending", () => {
  const { d, heard, placed } = setup();
  let open = false;
  d.place = (words) => open && (placed.push(words), true);
  d.start();
  heard[0].listening();
  heard[0].words("one");
  heard[0].words("two");
  heard[0].done();
  expect([d.phase, d.busy]).toEqual(["ready", true]);
  open = true;
  d.flush();
  expect(placed).toEqual(["one", "two"]);
  expect(d.busy).toBe(false);
});

test("the button stops, a double click keeps the last words, and one more press drops them", () => {
  const { d, log, heard } = setup();
  const focus = vi.fn();
  d.press(1, focus);
  expect(focus).toHaveBeenCalledOnce();
  heard[0].listening();
  d.press(1, focus);
  d.press(2, focus);
  expect([d.phase, ...log]).toEqual(["working", "start", "stop"]);
  d.press(1, focus);
  expect([d.phase, ...log]).toEqual(["ready", "start", "stop", "cancel"]);
  // Also from the keyboard, since words wait while the focus is on the button.
  d.press(0, focus);
  expect(focus).toHaveBeenCalledTimes(2);
});

test.each([
  ["", "Hej", "", "Hej"],
  ["Byt", "namn", "", " namn"],
  ["Byt ", "namn", "", "namn"],
  ["Byt", ", tack", "", ", tack"],
  ["Se (", "bilden", ")", "bilden"],
  ["Byt ", "namn", "på knappen", "namn "],
  ["Byt ", "namn", ".", "namn"],
  ["", " två\n rader ", "", "två rader"],
  ["Byt", "  ", "", ""],
])("%j + %j + %j", (before, words, after, want) => {
  expect(joined(before, words, after)).toBe(want);
});

test("the microphone opens only when no other window has it, and is given back once it has closed", () => {
  const { log, heard } = setup();
  const turns: (() => void)[] = [];
  const source: SpeechSource = {
    works: true,
    start(on) {
      heard.push(on);
      log.push("start");
      return { stop: () => void log.push("stop"), cancel: () => void log.push("cancel") };
    },
  };
  const d = new Dictation(source, (go) => (turns.push(go), () => void log.push("release")));
  d.start();
  expect([d.phase, ...log]).toEqual(["starting"]);
  d.cancel();
  expect(log).toEqual(["release"]);
  turns[0]();
  expect(log).toEqual(["release"]);
  d.start();
  turns[1]();
  heard[0].listening();
  d.stop();
  expect(log).toEqual(["release", "start", "stop", "release"]);
});

test("leaving gives back what could be read but was not placed, and nothing comes later", () => {
  const { d, log, heard, placed } = setup();
  d.place = () => false;
  d.start();
  heard[0].listening();
  heard[0].words("one");
  heard[0].guess("two");
  expect(d.leave()).toBe("one two");
  heard[0].words("late");
  expect([d.phase, d.busy, placed.length, ...log]).toEqual(["ready", false, 0, "start", "cancel"]);
});
