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
  const usual = (now: string) => (now ? `Som i Claude Code (${now})` : "Som i Claude Code");
  const listed = $derived(styr.engine?.models ?? []);
  const models = $derived([{ value: null as string | null, name: usual(modelNow && !model ? short(modelNow) : ""), about: "Det du har valt i dina egna inställningar" }, // The older ones, listed by their full name, would only make the choice longer.
    ...listed.filter((m) => m.value !== "default" && (!m.value.startsWith("claude-") || m.value === model)).map((m) => ({ value: m.value as string | null, name: m.displayName, about: m.description }))]);
  const modes = $derived([{ value: null as string | null, name: usual(MODES[(mode ? null : modeNow) ?? styr.engine?.mode ?? ""]?.name ?? ""), about: "Det du har valt i dina egna inställningar" }, ...Object.entries(MODES).map(([value, m]) => ({ value: value as string | null, ...m }))]);
  const modelName = $derived(model ? (listed.find((m) => m.value === model)?.displayName ?? short(model)) : modelNow ? short(modelNow) : (/(Opus|Sonnet|Haiku|Fable)( \d[\d.]*)?/.exec(listed.find((m) => m.value === "default")?.description ?? "")?.[0] ?? "Standardmodell"));
  const modeName = $derived(MODES[modeNow ?? mode ?? styr.engine?.mode ?? ""]?.name ?? "Som i Claude Code");
</script>

<Pick up label="Hur fritt agenten arbetar" value={mode} options={modes} onpick={onmode}>
  {#snippet button()}<span>{modeName}</span>{/snippet}
</Pick>
<Pick up label="Modell" value={model} options={models} onpick={onmodel}>
  {#snippet button()}<span>{modelName}</span>{/snippet}
</Pick>
