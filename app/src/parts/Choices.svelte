<!-- Which model, and how much the agent may do by itself. -->
<script lang="ts">
  import { styr } from "../lib/styr.svelte";
  import { MODES } from "../lib/words";
  import Pick from "./Pick.svelte";

  let { model, mode, modelNow, modeNow, onmodel, onmode }: {
    model: string | null;
    mode: string | null;
    modelNow?: string | null;
    modeNow?: string | null;
    onmodel: (m: string | null) => void;
    onmode: (m: string | null) => void;
  } = $props();

  /** claude-opus-5-6 → Opus 5.6 */
  const short = (id: string) => {
    const m = /claude-([a-z]+)-(\d+)(?:-(\d+))?/.exec(id);
    return m ? `${m[1][0].toUpperCase()}${m[1].slice(1)} ${m[2]}${m[3] && m[3].length < 3 ? `.${m[3]}` : ""}` : id;
  };
  const usual = (now: string) => ({ value: null as string | null, name: "Som vanligt", about: now ? `Det du har valt i Claude Code, nu ${now}` : "Det du har valt i Claude Code" });
  const listed = $derived(styr.engine?.models ?? []);
  const models = $derived([usual(modelNow && !model ? short(modelNow) : ""), // The older ones, listed by their full name, would only make the choice longer.
    ...listed.filter((m) => m.value !== "default" && (!m.value.startsWith("claude-") || m.value === model)).map((m) => ({ value: m.value as string | null, name: m.displayName, about: m.description }))]);
  const modes = $derived([usual(MODES[(mode ? null : modeNow) ?? styr.engine?.mode ?? ""]?.name ?? ""), ...Object.entries(MODES).map(([value, m]) => ({ value: value as string | null, ...m }))]);
  const modelName = $derived(model ? (listed.find((m) => m.value === model)?.displayName ?? short(model)) : modelNow ? short(modelNow) : (/(Opus|Sonnet|Haiku|Fable)( \d[\d.]*)?/.exec(listed.find((m) => m.value === "default")?.description ?? "")?.[0] ?? null));
  const modeName = $derived(MODES[modeNow ?? mode ?? styr.engine?.mode ?? ""]?.name ?? null);
</script>

<Pick up label="Hur fritt agenten arbetar" current={modeName ?? "Claude Codes behörigheter"} value={mode} options={modes} onpick={onmode}>
  {#snippet button()}<span>{modeName ?? "Behörighet"}</span>{/snippet}
</Pick>
<Pick up label="Modell" current={modelName ?? "Standardmodell"} value={model} options={models} onpick={onmodel}>
  {#snippet button()}<span>{modelName ?? "Modell"}</span>{/snippet}
</Pick>
