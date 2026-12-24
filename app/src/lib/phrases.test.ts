import { expect, test } from "vitest";
import { Phrases, PIECE, RATE } from "./phrases";

const tone = (level: number) => Float32Array.from({ length: PIECE }, (_, i) => (i % 2 ? level : -level));
/** Feeds `seconds` of one level and gives the phrases that ended, in seconds. */
function feed(p: Phrases, level: number, seconds: number) {
  const out: number[] = [];
  for (let i = 0; i < Math.round((seconds * RATE) / PIECE); i++) {
    const phrase = p.add(tone(level));
    if (phrase) out.push(phrase.length / RATE);
  }
  return out;
}

test("a pause ends a phrase, and a short one does not", () => {
  const p = new Phrases();
  expect(feed(p, 0.001, 3)).toEqual([]);
  expect([...feed(p, 0.1, 1), ...feed(p, 0.001, 0.5), ...feed(p, 0.1, 1)]).toEqual([]);
  const [phrase, ...more] = feed(p, 0.001, 5);
  expect(more).toEqual([]);
  // The speech, its short pause and a little on each side.
  expect(phrase).toBeGreaterThan(2.7);
  expect(phrase).toBeLessThan(3.5);
  expect(p.end()).toBeUndefined();
});

test("silence and an even noise give nothing", () => {
  for (const level of [0, 0.003, 0.015]) {
    const p = new Phrases();
    expect(feed(p, level, 40)).toEqual([]);
    expect(p.end()).toBeUndefined();
  }
});

test("speech at once, and up to the moment the microphone closes, is kept", () => {
  const p = new Phrases();
  expect(feed(p, 0.1, 1)).toEqual([]);
  expect(p.end()!.length / RATE).toBeCloseTo(1, 1);
});

test("quiet speech in a quiet room and speech over noise are heard", () => {
  for (const [room, voice] of [[0.0005, 0.006], [0.01, 0.05]]) {
    const p = new Phrases();
    feed(p, room, 2);
    feed(p, voice, 1);
    expect(feed(p, room, 2), String(room)).toHaveLength(1);
  }
});

test("long speech is cut where it is quietest, and no sound is lost", () => {
  const p = new Phrases();
  const cut = [...feed(p, 0.1, 21), ...feed(p, 0.03, 0.13), ...feed(p, 0.1, 9)];
  expect(cut).toHaveLength(1);
  expect(cut[0]).toBeGreaterThan(20.9);
  expect(cut[0]).toBeLessThan(21.3);
  expect(cut[0] + p.end()!.length / RATE).toBeCloseTo(30.1, 0);
});

test("the piece can be used again by the microphone, and loud sound does not wrap around", () => {
  const p = new Phrases();
  const piece = tone(2);
  p.add(piece);
  p.add(piece);
  piece.fill(0);
  const out = p.end()!;
  expect([Math.min(...out), Math.max(...out)]).toEqual([-32767, 32767]);
});

test("one key press is not speech, and a short word is", () => {
  const p = new Phrases();
  feed(p, 0.001, 1);
  expect([...feed(p, 0.1, 0.064), ...feed(p, 0.001, 2)]).toEqual([]);
  feed(p, 0.1, 0.064);
  expect(p.end(), "the key that turns the microphone off").toBeUndefined();
  feed(p, 0.001, 1);
  expect([...feed(p, 0.1, 0.2), ...feed(p, 0.001, 2)]).toHaveLength(1);
});

/** Samples louder than the room. */
const spoken = (phrase: Int16Array | undefined) => phrase?.filter((x) => Math.abs(x) > 3000).length ?? 0;

test("a cut in long speech loses nothing when the speaker is just pausing", () => {
  const p = new Phrases();
  feed(p, 0.001, 1);
  const pieces = Math.round((24 * RATE) / PIECE);
  let heard = 0;
  for (let i = 0; i < pieces; i++) heard += spoken(p.add(tone(0.1)));
  // The quietest piece comes first in the pause, so the cut falls right after the speech.
  for (const level of [0.0005, ...Array(40).fill(0.001)]) {
    const phrase = p.add(tone(level));
    heard += spoken(phrase);
    if (phrase) expect(spoken(phrase), "silence is not a phrase").toBeGreaterThan(0);
  }
  heard += spoken(p.end());
  expect(heard).toBe(pieces * PIECE);
});

test("a phrase that begins right after a pause keeps its soft beginning", () => {
  const p = new Phrases();
  feed(p, 0.001, 1);
  feed(p, 0.1, 1);
  while (!p.add(tone(0.001)));
  feed(p, 0.1, 1);
  expect(p.end()!.length / RATE).toBeGreaterThan(1.25);
});
