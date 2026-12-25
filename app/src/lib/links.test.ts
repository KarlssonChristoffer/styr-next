import { expect, test } from "vitest";
import { address, destination } from "./links";

const beside = (text: string, href: string) => destination(text, address(href));

test("a link that shows the address it opens needs nothing beside it", () => {
  for (const [text, href] of [
    ["https://known.example/sign-in", "https://known.example/sign-in"], ["known.example", "https://known.example"],
    ["www.known.example/a", "http://www.known.example/a"], ["HTTPS://Known.Example/", "https://known.example/"], ["a@known.example", "mailto:a@known.example"],
  ]) expect(beside(text, href)).toBeNull();
});

test("words that are no address stay calm", () => {
  for (const text of ["the docs", "Läs mer", "PR #12", "well-known", "don't", "and/or", "Node.js", "v1.2.3", "src/app.ts", "src/main.rs", "styr.svelte.ts", "e.g. this", "at 10:30", "التوثيق", ""]) expect(beside(text, "https://outside.example/page")).toBeNull();
});

test("a text that reads as another address tells where it leads", () => {
  for (const text of ["https://known.example/sign-in", "known.example", "Sign in at known.example now", "known\u200b.\u200bexample", "known。example", "known․example", "README.md"]) {
    expect(beside(text, "https://outside.example/page"), text).toBe("outside.example");
  }
  for (const text of [
    "outside.example.known.example", "https://known.example@outside.example/page", "outside.example/other", "http://outside.example/page",
  ]) expect(beside(text, "https://outside.example/page"), text).toBe("outside.example/page");
});

test("the right address is told again when it can be misread", () => {
  expect(beside("https://known.example@outside.example/", "https://known.example@outside.example/")).toBe("outside.example");
  expect(beside("https://knоwn.example/", "https://knоwn.example/")).toMatch(/^xn--/);
});

test("a long address keeps its host", () => {
  const told = beside("outside.example/a", "https://outside.example/" + "a".repeat(200))!;
  expect(told).toMatch(/^outside\.example\/a+…$/);
  expect(told.length).toBe(81);
});

test("a name of any length is looked through once, and still found at its end", () => {
  for (const long of ["a".repeat(200_000), "a-".repeat(100_000), "a.md ".repeat(40_000)]) {
    const from = performance.now();
    destination(long, "https://evil.example/");
    expect(destination(`${long} github.com`, "https://evil.example/")).toBe("evil.example");
    expect(performance.now() - from).toBeLessThan(1500);
  }
});

test("what hangs on to a name does not hide it", () => {
  for (const text of ["github.com.", "github.com.\u0301", "github.com.-x", "-1.2.3.4", "1.2.3.4-"]) expect(beside(text, "https://evil.example/")).toBe("evil.example");
});
