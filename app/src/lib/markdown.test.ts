import { expect, test } from "vitest";
import { blocks, draw, settled } from "./markdown";

test("a growing text keeps the blocks before the last", () => {
  const whole = "Hej **du**\n\n- a\n- b\n\n```ts\nconst x = 1;\n\nconst y = 2;\n```\n\nSlut";
  expect(blocks(whole)).toHaveLength(4);
  const early = blocks(whole.slice(0, 40));
  expect(blocks(whole).slice(0, early.length - 1)).toEqual(early.slice(0, -1));
});

test("marks that are not closed yet never show", () => {
  expect(settled("Se [länken](https://exa")).toBe("Se länken");
  expect(settled("Se [län")).toBe("Se län");
  expect(settled("Kör `npm te")).toBe("Kör `npm te`");
  expect(settled("Det är **vikt")).toBe("Det är **vikt**");
  expect(settled("Det är **")).toBe("Det är ");
  expect(settled("```ts\nconst a = `x")).toBe("```ts\nconst a = `x");
  expect(settled("Klar **text** och `kod`.")).toBe("Klar **text** och `kod`.");
});

/** Every short row is filled up to the width of the first. */
const table = (n: number) => `${"|a".repeat(n)}|\n${"|-".repeat(n)}|\n${"b\n".repeat(n)}`;
const WIDE = table(9000);

test("text made to be slow is drawn anyway", () => {
  for (const part of ["*a_", "_a*b~", "~~a_", "1. ", "- ", ">", "> ", "[", "    a\n***_*", "*a **b **a*~~~\n", "``` \\", WIDE, WIDE.replace("-|\n", "-|\n\t\n"), `${table(300)}\n`]) {
    const text = part.repeat(90_000 / part.length);
    const since = performance.now();
    for (const block of blocks(text)) draw(settled(block));
    expect(performance.now() - since, part).toBeLessThan(2000);
  }
}, 30_000);

test("ordinary marks are drawn in a long text too", () => {
  const line = "Some **bold**, _soft_ and ~~old~~ in snake_case, 2 * 3 * 4.\n";
  const page = draw(line.repeat(1500));
  for (const tag of ["<strong>bold", "<em>soft", "<del>old"]) expect(page.split(tag)).toHaveLength(1501);
});

test("a large ordinary table is drawn", () => {
  const page = draw(`|a|b|c|\n|-|-|-|\n${"|1|2|3|\n".repeat(5000)}`);
  expect(page.split("<tr>")).toHaveLength(5002);
});

test("tags too deep inside each other are shown as they are written", () => {
  for (const part of ["<marquee>x", "<del>x", "<ruby>a<rt>b", "<b></i>", "<DIV>"])
    for (const before of ["", "<div>", "a "]) expect(draw(before + part.repeat(300)), part).toMatch(/^<pre><code>/);
  // Many beside each other, also those that need no end.
  for (const part of ["<kbd>x</kbd>", "a<br>", "<li>a", "<details><summary>a</summary>b</details>"])
    expect(draw(`<div>${part.repeat(300)}</div>`), part).not.toMatch(/^<pre>/);
});

test("where a link leads is not text of its own", () => {
  expect(draw("[a]: https://example.com\n")).toBe("");
});

test("what is too deep to draw is shown as it is written", () => {
  const text = `${">".repeat(5000)} <b>&`;
  expect(blocks(text)).toEqual([text]);
  expect(draw(text)).toBe(`<pre><code>${text.replace("&", "&amp;").replace("<", "&lt;")}</code></pre>`);
  expect(draw("- ".repeat(9) + "a")).toContain("<li>a");
  expect(draw("-".repeat(200))).toContain("<hr>");
});
