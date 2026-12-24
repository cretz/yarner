// Edit mode: a side panel for the current beat. Re-run, fork, versions, the setup as it
// applies here (edit from here or everywhere, with history), state notes and the queue.

import type { StoryInfo } from "../api.ts";
import { gpuControl } from "../gpu.ts";
import { movieKeep, storyKeep } from "../keep.ts";
import type {
  Anchor,
  MediaAbout,
  ObjectRev,
  ObjectView,
  PlayView,
  PromptRev,
  PromptView,
  QueueEntry,
  Scope,
  SetupView,
  Took,
  Writing,
} from "../api.ts";
import type { Editor } from "../source.ts";
import {
  action,
  batch,
  bind,
  computed,
  each,
  effect,
  fmtDate,
  h,
  signal,
  toast,
  took,
  untrack,
  when,
  type Child,
} from "../ui.ts";
import { keyOf } from "./play.ts";
import { movieSettingsCard } from "../screens/movie-setup.ts";
import { storySettingsCard } from "../screens/setup.ts";

export interface EditCtx {
  edit: Editor;
  /** The story's info (background generation's time left). */
  info: () => Promise<StoryInfo>;
  play: string;
  view: () => PlayView | null;
  load: (p: Promise<PlayView>, toEnd?: boolean) => Promise<PlayView>;
  queue: () => QueueEntry[];
  writing: () => Writing | null;
  setupTick: () => number;
  /** The story map (in edit mode: jump anywhere). */
  map?: () => void;
  close: () => void;
  /** A movie (each screen is a clip) instead of a story: its own tabs and words. */
  movie?: boolean;
  /** Where in the film the clip on screen is ("Clip 4 of 15 · at 0:42 · Dock"). */
  where?: () => string | null;
}

type Tab = "screen" | "setup" | "settings" | "notes" | "queue";
const tabs = (movie: boolean): [Tab, string][] => [
  ["screen", movie ? "This clip" : "This screen"],
  ["setup", "Setup"],
  ["settings", "Settings"],
  ["notes", movie ? "Plan" : "Notes"],
  ["queue", "Queue"],
];

/** How long a screen's (or clip's) parts took to make, in a line; "" when nothing's known. */
export function tookLine(t: Took | undefined, movie: boolean): string {
  if (!t) return "";
  const parts: string[] = [];
  if (t.writing != null) parts.push(`written in ${took(t.writing)}`);
  if (t.screen != null) parts.push(`${movie ? "filmed" : "made"} in ${took(t.screen)}`);
  const sum = (xs: number[]) => xs.reduce((a, b) => a + b, 0);
  if (t.voices?.length)
    parts.push(
      `${t.voices.length} spoken line${t.voices.length > 1 ? "s" : ""} in ${took(sum(t.voices))}`,
    );
  if (t.sounds?.length)
    parts.push(
      `${t.sounds.length} sound${t.sounds.length > 1 ? "s" : ""} in ${took(sum(t.sounds))}`,
    );
  if (!parts.length) return "";
  const line = parts.join(", ");
  return line[0].toUpperCase() + line.slice(1) + ".";
}
/** The tab Edit last showed: it opens there again. */
const lastTab = signal<Tab>("screen");

/** Keep the screen on while Edit's queue is open and in view (watching the work go by on
 * a phone, the screen went dark). Let go once it's closed, another tab is picked or the
 * page is hidden; a browser that won't (an untrusted certificate, no support) is fine. */
export function queueWakeLock(editing: () => boolean): void {
  type Sentinel = {
    release(): Promise<void>;
    addEventListener(t: "release", f: () => void): void;
  };
  const wl = (
    navigator as unknown as {
      wakeLock?: { request(t: "screen"): Promise<Sentinel> };
    }
  ).wakeLock;
  if (!wl) return;
  const visible = signal(document.visibilityState === "visible");
  document.addEventListener("visibilitychange", () =>
    visible.set(document.visibilityState === "visible"),
  );
  let held: Sentinel | null = null;
  let want = false;
  effect(() => {
    want = editing() && lastTab() === "queue" && visible();
    if (want && !held)
      wl.request("screen").then(
        (s) => {
          if (want && !held) {
            held = s;
            // The browser lets go by itself when the page is hidden: asked again on return.
            s.addEventListener("release", () => {
              if (held === s) held = null;
            });
          } else void s.release().catch(() => {});
        },
        () => {},
      );
    if (!want && held) {
      const s = held;
      held = null;
      void s.release().catch(() => {});
    }
  });
}

interface Work {
  kind: "rerun" | "fork";
  key: string;
  versions: number;
}

export function promptTitle(id: string, movie = false): string {
  if (id === "story") return movie ? "The movie" : "Story";
  if (id === "style") return "Visual style";
  if (id.startsWith("here:")) return "Direction for one beat";
  if (id === "media") return "Pictures and video";
  if (id === "steer") return "Steer (from here on)";
  if (id === "pictures") return "Steer for pictures and video (from here on)";
  if (id.startsWith("next:")) return "Steer (the next beat)";
  return "Direction";
}

function whereText(anchor: Anchor, scope: Scope, beat: string | undefined): string {
  if (!anchor) return "everywhere";
  const at = anchor === beat ? "this beat" : "an earlier beat";
  return scope === "here" ? `${at} only` : `from ${at} on`;
}

export function editPanel(ctx: EditCtx): Node {
  const movie = !!ctx.movie;
  const what = movie ? "clip" : "screen";
  const TABS = tabs(movie);
  const beat = () => ctx.view()?.beat ?? null;
  const beatId = computed(() => beat()?.id);
  const setup = signal<SetupView | null>(null);
  const work = signal<Work | null>(null);

  effect(() => {
    ctx.setupTick();
    beatId();
    ctx.edit.setup(ctx.play).then(setup.set, (e: Error) => toast(e.message, "error"));
  });

  // A redo is done when the beat was re-written.
  effect(() => {
    const v = ctx.view();
    const w = work();
    if (!v || !w) return;
    if (w.kind === "rerun" && !v.regenerating && keyOf(v) !== w.key) {
      work.set(null);
      toast(movie ? "The clip was written again: it's filmed now." : "The screen was redone.");
    }
  });
  const busy = () => !!work() || !!ctx.view()?.regenerating;

  const note = signal("");

  // Only this screen: what comes after it stays.
  const redo = async () => {
    const v = ctx.view();
    if (!v) return;
    work.set({ kind: "rerun", key: keyOf(v), versions: 0 });
    try {
      await ctx.load(ctx.edit.rerun(ctx.play, note().trim() || undefined, "here"));
      note.set("");
    } catch (e) {
      work.set(null);
      throw e;
    }
  };
  const remove = async (withThis: boolean) => {
    if (
      !confirm(
        withThis
          ? `Delete this ${what} and everything after it?`
          : `Delete everything after this ${what}?`,
      )
    )
      return;
    await ctx.load(ctx.edit.deleteFrom(ctx.play, withThis));
    toast(withThis ? `Deleted this ${what} and what came after.` : "Deleted what came after.");
  };

  const beatSection = h(
    "section",
    null,
    h(
      "div",
      { class: "badges" },
      () => (beat()?.stale ? h("span", { class: "badge warn" }, "made with older setup") : null),
      () => (!movie && beat()?.pending ? h("span", { class: "badge" }, "not yet taken") : null),
      () => {
        const b = beat();
        return b?.label ? h("span", { class: "badge soft" }, b.label) : null;
      },
    ),
    () => {
      const b = beat();
      if (!b || b.versions.length < 2) return null;
      const i = b.version;
      return untrack(() =>
        h(
          "div",
          { class: "versions" },
          action("‹", () => ctx.load(ctx.edit.version(ctx.play, b.versions[i - 1])), {
            class: "icon",
            disabled: () => i === 0 || busy(),
            title: "Previous version",
          }),
          h("span", null, `Version ${i + 1} of ${b.versions.length}`),
          action("›", () => ctx.load(ctx.edit.version(ctx.play, b.versions[i + 1])), {
            class: "icon",
            disabled: () => i === b.versions.length - 1 || busy(),
            title: "Next version",
          }),
        ),
      );
    },
    when(busy, () =>
      h(
        "div",
        { class: "progress" },
        h("div", { class: "bar" }),
        h("span", null, () =>
          work()?.kind === "fork"
            ? "Writing a new version…"
            : movie
              ? "Writing this clip again…"
              : "Re-writing this beat…",
        ),
      ),
    ),
    () => {
      const w = ctx.where?.();
      return w ? h("p", { class: "clip-where", "data-where": "" }, w) : null;
    },
    h("p", { class: "muted small took", "data-took": "" }, () => tookLine(beat()?.took, movie)),
    h(
      "div",
      { class: "lines" },
      each(lines(beat), (l) =>
        h(
          "p",
          { class: l.speaker ? "said" : "narration" },
          l.speaker ? h("b", null, l.speaker) : null,
          l.text,
        ),
      ),
    ),
    h("textarea", {
      name: "redo-note",
      rows: 2,
      placeholder: movie
        ? 'Optional note for writing it again (e.g. "slower, and from behind her")'
        : 'Optional note for the redo (e.g. "she refuses, angrily")',
      ...bind(note),
    }),
    h(
      "div",
      { class: "row wrap" },
      action(movie ? "Write this clip again" : "Redo this screen", redo, {
        class: "primary",
        name: "redo",
        disabled: busy,
        title: movie
          ? "Write this clip again (with the note, if any), then film it. What comes after it stays."
          : "Write this screen again (with the note, if any). What comes after it stays.",
      }),
      action("Delete after this", () => remove(false), {
        name: "delete-after",
        disabled: busy,
        title: `Delete everything after this ${what} (written again as it's needed).`,
      }),
      action("Delete this and after", () => remove(true), {
        name: "delete-this",
        class: "danger",
        disabled: () => busy() || (ctx.view()?.depth ?? 0) <= 1,
        title: `Delete this ${what} and everything after it, and go back one.`,
      }),
    ),
    mediaBlock(ctx, movie),
  );

  // A movie's storyteller isn't given the story's picture guide.
  const promptIds = computed(() =>
    (setup()?.prompts ?? [])
      .map((p) => p.id)
      .filter((id) => !(movie && id === "media"))
      .join("\n"),
  );
  const objectIds = computed(() => (setup()?.objects ?? []).map((o) => o.id).join("\n"));
  const prompt = (id: string) => () => setup()?.prompts.find((p) => p.id === id) ?? null;
  const object = (id: string) => () => setup()?.objects.find((o) => o.id === id) ?? null;

  const setupSection = h(
    "section",
    null,
    h(
      "p",
      { class: "muted small" },
      movie
        ? "Changes apply to every new clip from now on. Clips already written stay as they are: write them again or delete them from This clip."
        : "Changes apply to every new screen from now on, anywhere in the story. Screens already written stay as they are: redo or delete them from This screen.",
    ),
    () => {
      const ids = promptIds();
      return untrack(() =>
        ids ? ids.split("\n").map((id) => promptCard(ctx, id, prompt(id), beatId, movie)) : null,
      );
    },
    () => {
      const ids = objectIds();
      return untrack(() =>
        ids ? ids.split("\n").map((id) => objectCard(ctx, object(id), beatId)) : null,
      );
    },
  );

  // The settings, as on the Setup screen (they apply everywhere). Drawn once, when
  // the setup first comes: redrawing on every change would drop edits not yet saved.
  const loaded = computed(() => setup() !== null);
  const settingsSection = h("section", null, () =>
    loaded()
      ? untrack(() =>
          movie
            ? movieSettingsCard(
                ctx.edit,
                structuredClone(setup()!.settings),
                undefined,
                "Changes apply to every new clip from now on. Clips already made stay as they are.",
              )
            : storySettingsCard(
                ctx.edit,
                structuredClone(setup()!.settings),
                () => setup()?.objects ?? [],
                "Changes apply to every new screen from now on, anywhere in the story. Screens already written stay as they are.",
              ),
        )
      : null,
  );

  const panes: Record<Tab, Node> = {
    screen: beatSection,
    setup: setupSection,
    settings: settingsSection,
    notes: stateSection(ctx),
    queue: queueSection(ctx),
  };
  const working = () => ctx.queue().filter((j) => !j.lined).length;
  return h(
    "div",
    {
      class: "edit-panel",
      role: "dialog",
      "aria-label": "Edit",
      onClick: (e: Event) => e.stopPropagation(),
    },
    h(
      "header",
      null,
      h(
        "div",
        { class: "grow" },
        h("h2", null, "Edit"),
        h("small", { class: "muted" }, movie ? "The movie is paused" : "Play is paused"),
      ),
      ctx.map
        ? h(
            "button",
            {
              class: "map-open",
              title: movie ? "Map of the movie: jump anywhere (M)" : "Story map: jump anywhere (M)",
              onClick: ctx.map,
            },
            "Map",
          )
        : null,
      h(
        "button",
        {
          class: "icon close",
          title: "Leave edit mode (E)",
          onClick: ctx.close,
        },
        "×",
      ),
    ),
    h(
      "nav",
      { class: "edit-tabs", role: "tablist" },
      TABS.map(([t, name]) =>
        h(
          "button",
          {
            role: "tab",
            "data-tab": t,
            "aria-selected": () => String(lastTab() === t),
            "class:on": () => lastTab() === t,
            onClick: () => lastTab.set(t),
          },
          name,
          t === "queue"
            ? h("span", { class: "count" }, () => (working() ? String(working()) : ""))
            : null,
        ),
      ),
    ),
    h(
      "div",
      { class: "edit-scroll" },
      h(
        "div",
        { class: "edit-body" },
        TABS.map(([t]) =>
          h(
            "div",
            {
              class: "edit-pane",
              "data-pane": t,
              hidden: () => lastTab() !== t,
            },
            panes[t],
          ),
        ),
      ),
    ),
  );
}

const lines = (beat: () => PlayView["beat"]) => () => beat()?.lines ?? [];

/** The picture or video on screen: the prompt it was made from, word for word, and
 * trying it again (that prompt as is, or changed), with earlier takes to put back. The
 * beat and its words stay as they are. */
function mediaBlock(ctx: EditCtx, movie = false): Node {
  const screen = computed(() => ctx.view()?.beat?.screen ?? null);
  const which = computed(() => {
    const m = screen();
    return m && m.kind !== "audio" ? `${m.id}|${m.status}|${m.take ?? 0}` : "";
  });
  const about = signal<MediaAbout | null>(null);
  // Which screen picture `about` was last fetched for (so "nothing to show" can be told
  // from "not fetched yet").
  const fetched = signal("");
  const text = signal("");
  const sending = signal(false);
  const fetch = (w: string) =>
    ctx.edit.mediaAbout(w.split("|")[0]).then(
      (a) => {
        if (untrack(which) !== w) return;
        // The text first: the block is drawn from `about` with it in place (kept as
        // typed while the same take is checked on again).
        const was = untrack(about);
        if (!was || was.id !== a.id || was.sent?.at !== a.sent?.at)
          text.set(a.redo_prompt ?? a.sent?.prompt ?? a.asked);
        // Unchanged: left as drawn (checking on a take being made doesn't redraw it).
        const same =
          !!was &&
          was.id === a.id &&
          was.status === a.status &&
          was.redoing === a.redoing &&
          was.redo_prompt === a.redo_prompt &&
          was.redo_failed === a.redo_failed &&
          was.sent?.at === a.sent?.at &&
          was.earlier.length === a.earlier.length;
        if (!same) about.set(a);
        fetched.set(w);
      },
      (e: Error) => toast(e.message, "error"),
    );
  effect(() => {
    const w = which();
    if (!w) return batch(() => (about.set(null), fetched.set("")));
    void fetch(w);
  });
  // While a new take is being made (the reader plays on), check on it now and then.
  effect(() => {
    if (!about()?.redoing) return;
    const t = setInterval(() => {
      const w = untrack(which);
      if (w) void fetch(w);
    }, 3000);
    return () => clearInterval(t);
  });
  const original = () => {
    const a = about();
    return a ? (a.redo_prompt ?? a.sent?.prompt ?? a.asked) : "";
  };
  const changed = () => text().trim() !== original().trim();
  const making = () => screen()?.status === "requested" || !!about()?.redoing;
  const go = async (prompt?: string) => {
    const a = about();
    if (!a) return;
    sending.set(true);
    try {
      await ctx.edit.retryMedia(a.id, prompt);
      toast(
        prompt
          ? "Making it again with your prompt. Play on: it swaps in when it's ready."
          : "Making it again. Play on: it swaps in when it's ready.",
      );
      const w = untrack(which);
      if (w) await fetch(w);
    } finally {
      sending.set(false);
    }
  };
  // For tests and tools: "" while it's fetched, "none" (nothing to try again: no picture,
  // or an uploaded one), or "prompt" (its prompt, to try again with).
  const state = () => {
    const w = which();
    if (!w) return "none";
    if (fetched() !== w) return "";
    const a = about();
    return a && (a.asked.trim() || a.sent) ? "prompt" : "none";
  };
  return h("div", { class: "media-about", "data-about": state }, () => {
    const a = about();
    // Nothing to try again: an uploaded picture (a setup reference) has no prompt.
    if (!a || (!a.asked.trim() && !a.sent)) return null;
    const what = a.kind === "video" ? "video" : "picture";
    // Read untracked: the view is fetched again every few seconds (a new object each
    // time), and redrawing here would replace the prompt box being read or typed in.
    const elsewhere = untrack(() => screen()?.id !== ctx.view()?.beat?.shows?.id);
    return untrack(() =>
      h(
        "div",
        { class: "subform" },
        h(
          "h3",
          null,
          movie
            ? "This clip's video"
            : a.kind === "video"
              ? "Video on screen"
              : "Picture on screen",
        ),
        h(
          "p",
          { class: "muted small" },
          a.sent
            ? `Sent to ${a.sent.model}${a.sent.refs.length ? ` with ${a.sent.refs.length} reference picture${a.sent.refs.length > 1 ? "s" : ""}` : ""}${a.sent.loras.length ? `, ${a.sent.loras.length} LoRA${a.sent.loras.length > 1 ? "s" : ""}` : ""}${a.sent.voices ? `, ${a.sent.voices} voice clip${a.sent.voices > 1 ? "s" : ""}` : ""}, word for word:`
            : making()
              ? `Being made. What the storyteller asked for:`
              : `Made before prompts were kept: what the storyteller asked for (styles, descriptions and the like were added to it when sent).`,
        ),
        h("textarea", {
          name: "media-prompt",
          rows: 8,
          value: () => text(),
          onInput: (e: Event) => text.set((e.target as HTMLTextAreaElement).value),
        }),
        a.error && a.status === "failed"
          ? h("p", { class: "small danger" }, `It failed: ${a.error}`)
          : null,
        a.redo_failed
          ? h(
              "p",
              { class: "small danger" },
              `Trying it again failed (this one stayed): ${a.redo_failed}`,
            )
          : null,
        elsewhere && !movie
          ? h(
              "p",
              { class: "muted small" },
              `This ${what} is from an earlier screen: trying it again changes it there too.`,
            )
          : null,
        movie
          ? h(
              "p",
              { class: "muted small" },
              "Edit the prompt and film it again with your words: they go to the video model as they are. Clips that carry its take on are filmed again after it.",
            )
          : null,
        h(
          "div",
          { class: "row wrap" },
          action(movie ? "Film it again" : `Try the ${what} again`, () => go(), {
            name: "media-retry",
            disabled: () => making() || sending(),
            title: movie
              ? "Film the clip again from its prompt as it stands"
              : `Make the ${what} again from the story as it stands (the beat's words stay)`,
          }),
          action(
            movie ? "Film it with this prompt" : "Try again with this prompt",
            () => go(text().trim()),
            {
              name: "media-retry-prompt",
              class: "primary",
              disabled: () => making() || sending() || !changed() || !text().trim(),
              title: "Sent word for word: nothing is added to it",
            },
          ),
        ),
        () =>
          making()
            ? h(
                "p",
                { class: "muted small" },
                `Making the ${what} again… This one stays until the new one is ready: play on, it swaps in by itself.`,
              )
            : null,
        a.earlier.length
          ? h(
              "div",
              { class: "takes" },
              h("p", { class: "muted small" }, "Earlier takes (newest last):"),
              ...a.earlier.map((prompt, i) =>
                h(
                  "div",
                  { class: "row" },
                  h(
                    "span",
                    { class: "small grow", title: prompt ?? "" },
                    `Take ${i + 1}${prompt ? `: ${prompt.slice(0, 60)}${prompt.length > 60 ? "…" : ""}` : ""}`,
                  ),
                  action("Put back", () => ctx.edit.putBackMedia(a.id, i), {
                    class: "link",
                    name: "media-put-back",
                    disabled: () => making(),
                    title: "Show this take again (the one on screen goes among the earlier ones)",
                  }),
                ),
              ),
            )
          : null,
      ),
    );
  });
}

function timeline<T extends { rev: string; at: number; anchor: Anchor }>(
  ctx: EditCtx,
  items: T[],
  current: string | undefined,
  beat: string | undefined,
  scopeOf: (t: T) => Scope,
  body: (t: T) => Child,
): Node {
  return h(
    "ol",
    { class: "timeline" },
    items.map((t) =>
      h(
        "li",
        { "class:current": t.rev === current },
        h(
          "div",
          { class: "tl-head" },
          h("time", null, fmtDate(t.at)),
          h("small", { class: "muted" }, whereText(t.anchor, scopeOf(t), beat)),
        ),
        body(t),
        t.anchor || items.length > 1
          ? action("Make this the version everywhere", () => ctx.edit.everywhere(t.rev), {
              class: "link",
            })
          : null,
      ),
    ),
  );
}

function promptCard(
  ctx: EditCtx,
  id: string,
  p: () => PromptView | null,
  beatId: () => string | undefined,
  movie: boolean,
): Node {
  const editing = signal(false);
  const draft = signal("");
  const showHistory = signal(false);
  return h(
    "div",
    { class: "card", "data-prompt": id },
    h(
      "div",
      { class: "card-head" },
      h("strong", null, promptTitle(id, movie)),
      h("small", { class: "muted" }, () => {
        const x = p();
        return x ? whereText(x.anchor, x.scope, beatId()) : "";
      }),
      h("span", { class: "grow" }),
      h(
        "button",
        { class: "link", onClick: () => showHistory.update((x) => !x) },
        () => `History (${p()?.history.length ?? 0})`,
      ),
      h(
        "button",
        {
          class: "link",
          onClick: () => {
            draft.set(p()?.text ?? "");
            editing.update((x) => !x);
          },
        },
        () => (editing() ? "Cancel" : "Edit"),
      ),
    ),
    () =>
      editing()
        ? untrack(() =>
            h(
              "div",
              { class: "subform" },
              h("textarea", { name: `prompt-${id}`, rows: 5, ...bind(draft) }),
              action(
                "Save",
                async () => {
                  // Everywhere, from now on.
                  await ctx.edit.setPrompt(id, draft(), null, "from_here");
                  editing.set(false);
                },
                { class: "primary" },
              ),
            ),
          )
        : h("p", { class: "prompt-text" }, () => p()?.text ?? ""),
    () =>
      showHistory()
        ? (() => {
            const x = p();
            return untrack(() =>
              x
                ? timeline<PromptRev>(
                    ctx,
                    x.history,
                    x.rev,
                    beatId(),
                    (t) => t.scope,
                    (t) => h("p", { class: "tl-text" }, t.text || h("em", null, "(cleared)")),
                  )
                : null,
            );
          })()
        : null,
  );
}

function objectCard(
  ctx: EditCtx,
  o: () => ObjectView | null,
  beatId: () => string | undefined,
): Node {
  const editing = signal(false);
  const name = signal("");
  const desc = signal("");
  const showHistory = signal(false);
  return h(
    "div",
    { class: "card object" },
    h(
      "div",
      { class: "card-head" },
      h("strong", null, () => o()?.name ?? ""),
      h("small", { class: "muted" }, () => {
        const x = o();
        return x ? whereText(x.anchor, "from_here", beatId()) : "";
      }),
      h("span", { class: "grow" }),
      h(
        "button",
        { class: "link", onClick: () => showHistory.update((x) => !x) },
        () => `History (${o()?.history.length ?? 0})`,
      ),
      h(
        "button",
        {
          class: "link",
          onClick: () => {
            name.set(o()?.name ?? "");
            desc.set(o()?.description ?? "");
            editing.update((x) => !x);
          },
        },
        () => (editing() ? "Cancel" : "Edit"),
      ),
    ),
    () =>
      editing()
        ? untrack(() =>
            h(
              "div",
              { class: "subform" },
              h("input", { name: "object-name", ...bind(name) }),
              h("textarea", {
                name: "object-description",
                rows: 4,
                ...bind(desc),
              }),
              action(
                "Save",
                async () => {
                  const x = o();
                  if (!x) return;
                  await ctx.edit.putObject({
                    id: x.id,
                    name: name(),
                    description: desc(),
                    refs: x.refs.map(([r]) => r),
                    talks: x.talks,
                    voice: x.voice,
                    anchor: null,
                  });
                  editing.set(false);
                },
                { class: "primary" },
              ),
            ),
          )
        : h("p", { class: "prompt-text" }, () => o()?.description ?? ""),
    () =>
      showHistory()
        ? (() => {
            const x = o();
            return untrack(() =>
              x
                ? timeline<ObjectRev>(
                    ctx,
                    x.history,
                    x.rev,
                    beatId(),
                    () => "from_here",
                    (t) =>
                      h(
                        "p",
                        { class: "tl-text" },
                        t.removed ? h("em", null, "(removed)") : `${t.name}: ${t.description}`,
                      ),
                  )
                : null,
            );
          })()
        : null,
  );
}

/** A movie's whole plan, as the storyteller wrote it, with the clip on screen marked:
 * fetched when Notes opens and again when the clip changes. */
function wholePlan(ctx: EditCtx): Node {
  const plan = signal<string | null>(null);
  const beatId = computed(() => ctx.view()?.beat?.id);
  effect(() => {
    beatId();
    ctx.edit.plan(ctx.play).then(
      (r) => plan.set(r.plan),
      () => plan.set(null),
    );
  });
  return h("div", null, h("h3", null, "The whole plan"), () =>
    plan() === null
      ? h("p", { class: "muted small" }, "Not planned yet.")
      : h("p", { class: "plan-text" }, plan()!),
  );
}

function stateSection(ctx: EditCtx): Node {
  return h(
    "section",
    null,
    h("h3", null, ctx.movie ? "This clip in the plan" : "This scene"),
    () =>
      (ctx.view()?.scene?.length ?? 0) === 0
        ? h(
            "p",
            { class: "muted small" },
            ctx.movie ? "Not planned yet." : "No scene planned at this point.",
          )
        : null,
    h(
      "dl",
      { class: "notes" },
      each(
        () => ctx.view()?.scene ?? [],
        ([k, v]) => [h("dt", null, k), h("dd", null, v)],
      ),
    ),
    // A story's notes on how things stand (a movie keeps it all in its plan).
    ctx.movie ? null : h("h3", null, "How things are now"),
    () =>
      !ctx.movie && (ctx.view()?.state.length ?? 0) === 0
        ? h("p", { class: "muted small" }, "Nothing noted at this point.")
        : null,
    ctx.movie
      ? null
      : h(
          "dl",
          { class: "notes" },
          each(
            () => ctx.view()?.state ?? [],
            ([k, v]) => [h("dt", null, k), h("dd", null, v)],
          ),
        ),
    ctx.movie ? wholePlan(ctx) : null,
  );
}

function queueSection(ctx: EditCtx): Node {
  const clock = (x: number) => {
    const t = Math.round(x);
    return `${Math.floor(t / 60)}:${String(t % 60).padStart(2, "0")}`;
  };
  const kindWord = (k: QueueEntry["kind"]) =>
    k === "image" ? "picture" : k === "video" ? "video" : k === "text" ? "writing" : "job";
  const row = (j: QueueEntry) =>
    h(
      "li",
      { "class:running": j.running, "class:lined": !!j.lined },
      h(
        "div",
        { class: "q-head" },
        h("span", { class: "q-label" }, j.label ?? kindWord(j.kind)),
        h(
          "span",
          { class: "q-time" },
          j.running
            ? (j.progress != null ? `${Math.round(j.progress * 100)}% · ` : "") +
                (j.secs != null ? clock(j.secs) : "")
            : j.lined
              ? "waiting for a slot"
              : `in line${j.secs != null ? ` · ${clock(j.secs)}` : ""}`,
        ),
      ),
      h(
        "div",
        { class: "q-meta muted" },
        `${kindWord(j.kind)} · priority ${j.priority}`,
        j.priority >= 1000 ? h("span", { class: "badge warn" }, "you're waiting") : null,
      ),
      j.running
        ? h(
            "div",
            { class: "q-bar", "class:unknown": j.progress == null },
            h("div", {
              style: `width:${Math.round((j.progress ?? 0) * 100)}%`,
            }),
          )
        : null,
    );
  const sent = () => ctx.queue().filter((j) => !j.lined);
  const lined = () => ctx.queue().filter((j) => j.lined);
  return h(
    "section",
    null,
    gpuControl(),
    ctx.movie ? movieKeep(ctx.edit, ctx.info) : storyKeep(ctx.edit, ctx.info),
    () => (ctx.queue().length ? null : h("p", { class: "muted small" }, "Idle: nothing to make.")),
    () => (sent().length ? h("h3", null, "Being made") : null),
    h("ul", { class: "queue" }, each(sent, row)),
    () => (lined().length ? h("h3", null, "Lined up next") : null),
    h("ul", { class: "queue" }, each(lined, row)),
    () => {
      const w = ctx.writing();
      if (!w || ctx.movie) return null;
      const s = (x: number) => `${x < 10 ? x.toFixed(1) : Math.round(x)}s`;
      return h(
        "p",
        { class: "muted small", "data-writing": "" },
        `Beats take about ${s(w.wall_secs)}, first line after ${s(w.first_line_secs)}; ` +
          `${Math.round(w.resumed * 100)}% continued from cache (last ${w.samples}).`,
      );
    },
    h("p", { class: "muted small" }, "Updates every couple of seconds."),
  );
}
