import { expect, test } from "vitest";
import { blocks } from "./markdown";

test("a growing text keeps the blocks before the last", () => {
  const whole = "Hej **du**\n\n- a\n- b\n\n```ts\nconst x = 1;\n\nconst y = 2;\n```\n\nSlut";
  expect(blocks(whole)).toHaveLength(4);
  const early = blocks(whole.slice(0, 40));
  expect(blocks(whole).slice(0, early.length - 1)).toEqual(early.slice(0, -1));
});
