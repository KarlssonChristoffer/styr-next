import { expect, test } from "vitest";
import { steps } from "./steps";
import type { Item } from "./types";

let id = 0;
const ran = (name: string, input: object, output = "") => ({ kind: "tool", id: ++id, name, input, output, status: "ok" }) as unknown as Item;

test("follows the list the agent keeps", () => {
  const all = [ran("TaskCreate", { subject: "Läs" }, "Task #1 created successfully: Läs"), ran("TaskCreate", { subject: "Ändra" }, "Task #2 created successfully: Ändra")];
  expect(steps([...all, ran("TaskUpdate", { taskId: "1", status: "completed" }), ran("TaskUpdate", { taskId: "2", status: "in_progress" })])).toEqual([
    { text: "Läs", state: "completed" },
    { text: "Ändra", state: "in_progress" },
  ]);
  expect(steps([...all, ran("TaskUpdate", { taskId: "1", status: "deleted" })])).toHaveLength(1);
});

test("a new list replaces a finished one, and the older tool works too", () => {
  const done = [ran("TaskCreate", { subject: "Gammalt" }, "Task #1 created"), ran("TaskUpdate", { taskId: "1", status: "completed" })];
  expect(steps([...done, ran("TaskCreate", { subject: "Nytt" }, "Task #2 created")]).map((s) => s.text)).toEqual(["Nytt"]);
  expect(steps([ran("TodoWrite", { todos: [{ content: "A", status: "pending" }] })])).toEqual([{ text: "A", state: "pending" }]);
});
