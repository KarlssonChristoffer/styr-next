import { expect, test } from "vitest";
import { blocks, settled } from "./markdown";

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
