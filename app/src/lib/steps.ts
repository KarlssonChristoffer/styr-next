import type { Item, ToolItem } from "./types";

export interface Step {
  text: string;
  state: "pending" | "in_progress" | "completed";
}

const LISTS = new Set(["TodoWrite", "TaskCreate", "TaskUpdate", "TaskList", "TaskGet"]);
/** Tools that only keep the agent's own list. The list is shown instead of them. */
export const keepsList = (t: ToolItem) => LISTS.has(t.name);

/** The agent's own to-do list as it stands now, from the tools it keeps it with. */
export function steps(items: Item[]): Step[] {
  let list = new Map<string, Step>();
  for (const t of items) {
    if (t.kind !== "tool" || t.status === "failed") continue;
    if (t.name === "TodoWrite") {
      list = new Map((Array.isArray(t.input?.todos) ? t.input.todos : []).map((x: any, i: number) => [String(i), { text: String(x.content ?? ""), state: x.status ?? "pending" }]));
    } else if (t.name === "TaskCreate") {
      // A new list after a finished one starts over.
      if (list.size && [...list.values()].every((s) => s.state === "completed")) list.clear();
      const id = /#(\w+)/.exec(t.output)?.[1] ?? `new-${t.id}`;
      list.set(id, { text: String(t.input?.subject ?? ""), state: "pending" });
    } else if (t.name === "TaskUpdate") {
      const id = String(t.input?.taskId ?? "");
      const old = list.get(id);
      if (!old) continue;
      if (t.input.status === "deleted") list.delete(id);
      else list.set(id, { text: t.input.subject ?? old.text, state: t.input.status ?? old.state });
    }
  }
  return [...list.values()].filter((s) => s.text);
}
