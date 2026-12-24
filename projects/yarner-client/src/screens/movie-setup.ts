// Movie setup: what the movie is about, how it looks, extra direction, its cast (people,
// places and things, each with a reference picture; a voice for whoever speaks) and its
// settings. A movie's own screen: it shares nothing a reader sees with a story's setup.

import { pausedBanner } from "../gpu.ts";
import { movieKeep, needPicturesNote, unpictured } from "../keep.ts";
import type { Settings, SetupView, StoryInfo } from "../api.ts";
import type { Nav } from "../main.ts";
import { authorPlay, openNewFromSetup } from "./home.ts";
import {
  directionsCard,
  keepUnsaved,
  modelPickers,
  objectsCard,
  promptField,
  saveSettingsButton,
  saveSetup,
  settingsForm,
  sizePickers,
  titleField,
  type ModelField,
} from "./setup.ts";
import type { Editor, Source } from "../source.ts";
import { action, h, onCleanup, signal, toast, untrack, when, type Signal } from "../ui.ts";

/** A movie's model settings: every clip is made by the video model with references. */
const MOVIE_MODELS: ModelField[] = [
  ["text_model", "Text model (writes the plan and every clip)", (m) => m.kind === "text"],
  ["video_ref_model", "Video model", (m) => m.kind === "video" && m.max_refs > 0],
  ["image_model", "Picture model (reference pictures)", (m) => m.kind === "image"],
  [
    "image_edit_model",
    "Picture model with references (reference pictures from others)",
    (m) => m.kind === "image" && m.max_refs > 0,
  ],
  [
    "voice_model",
    "Voice model (a cast member's voice clips)",
    (m) => !!m.audio?.speech && m.audio.clone,
  ],
  [
    "voice_design_model",
    "Voice design model (a voice from a description)",
    (m) => !!m.audio?.speech && m.audio.instruct,
  ],
];

export function movieSetupScreen(src: Source, nav: Nav): Node {
  const ed = src.edit;
  if (!ed) return h("div", { class: "page" }, h("p", null, "This movie can't be edited."));
  const setup = signal<SetupView | null>(null);
  const info = signal<StoryInfo | null>(null);
  const reload = () => ed.setup(null).then(setup.set, (e: Error) => toast(e.message, "error"));
  void reload();
  src.info().then(info.set, () => {});
  let timer = 0;
  onCleanup(
    src.subscribe(null, (m) => {
      if (m.type === "setup" || m.type === "media" || m.type === "resync") {
        clearTimeout(timer);
        timer = window.setTimeout(reload, 150);
      }
      if (m.type === "error") toast(m.message, "error");
    }),
  );

  const watch = async () => {
    await saveSetup();
    const v = setup();
    const missing = v ? unpictured(v) : [];
    if (missing.length) {
      toast(needPicturesNote(missing), "error");
      return;
    }
    nav.go({ to: "play", play: await authorPlay(src), edit: true });
  };

  return h(
    "div",
    { class: "page setup" },
    h(
      "header",
      { class: "page-head" },
      action("‹ Movie home", async () => (await saveSetup(), nav.go({ to: "home" })), {
        class: "link",
      }),
      h("h1", null, "Setup"),
      h("span", { class: "grow" }),
      h(
        "button",
        {
          class: "link",
          name: "new-from-setup",
          title: "Start over in a new movie with this setup (this one stays)",
          onClick: () =>
            saveSetup().then(
              () => openNewFromSetup(src, nav, info()?.title ?? "", "movie"),
              (e: Error) => toast(e.message, "error"),
            ),
        },
        "New movie from this setup",
      ),
      action("Watch the movie", watch, {
        class: "primary",
        name: "start",
        title: "Watch it as it's made: clips are written and filmed just ahead of you",
      }),
    ),
    pausedBanner(),
    () => {
      const i = info();
      return i ? untrack(() => titleField(ed, i)) : null;
    },
    // Set the movie up and have it made in the background: all from here.
    movieKeep(ed, () => src.info(), saveSetup),
    () => {
      const v = setup();
      const missing = v ? unpictured(v) : [];
      return missing.length
        ? h("p", { class: "warning need-pictures" }, needPicturesNote(missing))
        : null;
    },
    () => (setup() ? null : h("p", { class: "muted" }, "Loading...")),
    when(setup, () => body(ed, src, setup as Signal<SetupView>, reload)),
  );
}

function body(
  ed: Editor,
  src: Source,
  setup: Signal<SetupView>,
  reload: () => Promise<unknown>,
): Node[] {
  const promptText = (id: string) => setup.peek().prompts.find((p) => p.id === id)?.text ?? "";
  return [
    h(
      "p",
      { class: "muted small", name: "applies-note" },
      "Changes apply to every new clip from now on. Clips already made stay as they are (make them again from Edit while watching).",
    ),
    h(
      "section",
      { class: "card" },
      h("h2", null, "The movie"),
      h(
        "p",
        { class: "muted small" },
        "What happens in it? Who is in it, where is it set, what is the tone? Write as much or as little as you like.",
      ),
      promptField(
        ed,
        "story",
        promptText("story"),
        8,
        "Two lighthouse keepers find a door in the rock that wasn't there yesterday…",
      ),
    ),
    h(
      "section",
      { class: "card" },
      h("h2", null, "Visual style"),
      h("p", { class: "muted small" }, "How the movie should look."),
      promptField(
        ed,
        "style",
        promptText("style"),
        3,
        "Anamorphic 35mm film, muted teal and amber, soft practical light",
      ),
    ),
    directionsCard(ed, setup, reload, {
      about: "Anything else the writer should keep in mind.",
      example: "e.g. Keep the camera handheld; no narration.",
    }),
    objectsCard(ed, src, setup, reload, {
      title: "Cast, places and things",
      about:
        "Everyone and everything the movie should know about. Each needs a reference picture (that's how the video model knows them); give whoever speaks a voice.",
      add: "Add to the cast",
      movie: true,
    }),
    untrack(() => movieSettingsCard(ed, setup.peek().settings, keepUnsaved)),
  ];
}

/** A movie's settings. */
export function movieSettingsCard(
  ed: Editor,
  initial: Settings,
  /** Given the card's save, for a form that saves everything at once (the setup's). */
  register?: (save: () => Promise<void>) => void,
  note?: string,
): Node {
  const f = settingsForm(ed, initial, register);
  const { s, set } = f;
  return h(
    "section",
    { class: "card" },
    h("h2", null, "Settings"),
    note ? h("p", { class: "muted small" }, note) : null,
    h(
      "div",
      { class: "grid2" },
      h(
        "label",
        null,
        "Shortest length (minutes)",
        h("input", {
          type: "number",
          name: "min_minutes",
          min: 0.5,
          max: 120,
          step: 0.5,
          value: () => String(s().min_minutes ?? 4),
          onChange: (e: Event) => {
            const v = Number((e.target as HTMLInputElement).value);
            set("min_minutes", Math.min(120, Math.max(0.5, Number.isFinite(v) ? v : 4)));
          },
        }),
      ),
      h(
        "label",
        null,
        "Longest length (minutes)",
        h("input", {
          type: "number",
          name: "max_minutes",
          min: 0.5,
          max: 120,
          step: 0.5,
          value: () => String(s().max_minutes ?? 6),
          onChange: (e: Event) => {
            const v = Number((e.target as HTMLInputElement).value);
            set("max_minutes", Math.min(120, Math.max(0.5, Number.isFinite(v) ? v : 6)));
          },
        }),
      ),
      h(
        "label",
        null,
        "Longest clip (seconds)",
        h("input", {
          type: "number",
          name: "clip_secs",
          min: 2,
          max: 30,
          step: 1,
          value: () => String(s().clip_secs ?? 15),
          onChange: (e: Event) => {
            const v = Number((e.target as HTMLInputElement).value);
            set("clip_secs", Math.min(30, Math.max(2, Number.isFinite(v) ? v : 15)));
          },
        }),
      ),
      h(
        "label",
        { class: "check" },
        h("input", {
          type: "checkbox",
          name: "one_take",
          checked: () => !!s().one_take,
          onChange: (e: Event) => set("one_take", (e.target as HTMLInputElement).checked),
        }),
        h(
          "span",
          null,
          "One unbroken chain (every clip carries on from the last frame of the one before)",
        ),
      ),
      h(
        "label",
        null,
        "Shots in a clip (1: no cuts inside a clip)",
        h("input", {
          type: "number",
          name: "clip_shots",
          min: 1,
          max: 6,
          step: 1,
          value: () => String(s().clip_shots ?? 3),
          onChange: (e: Event) => {
            const v = Number((e.target as HTMLInputElement).value);
            set("clip_shots", Math.min(6, Math.max(1, Number.isFinite(v) ? Math.round(v) : 3)));
          },
        }),
      ),
      () =>
        s().one_take
          ? null
          : h(
              "label",
              { class: "check" },
              h("input", {
                type: "checkbox",
                name: "join_takes",
                checked: () => (s().take_clips ?? 2) > 1,
                onChange: (e: Event) =>
                  set("take_clips", (e.target as HTMLInputElement).checked ? 2 : 1),
              }),
              h(
                "span",
                null,
                "Join clips into takes (a clip can carry on from the last frame of the one before)",
              ),
            ),
      () =>
        !s().one_take && (s().take_clips ?? 2) > 1
          ? h(
              "label",
              null,
              "Longest take (clips)",
              h("input", {
                type: "number",
                name: "take_clips",
                min: 2,
                max: 10,
                step: 1,
                value: () => String(s().take_clips ?? 2),
                onChange: (e: Event) => {
                  const v = Number((e.target as HTMLInputElement).value);
                  set("take_clips", Math.min(10, Math.max(2, Number.isFinite(v) ? v : 2)));
                },
              }),
            )
          : null,
      h(
        "p",
        { class: "muted small" },
        "In a take, each clip after the first starts from the last frame of the one before. Making a clip again makes the rest of its take again, so short takes keep a redo small.",
      ),
      h(
        "label",
        { class: "check" },
        h("input", {
          type: "checkbox",
          name: "plan_think",
          checked: () => s().plan_think ?? true,
          onChange: (e: Event) => set("plan_think", (e.target as HTMLInputElement).checked),
        }),
        h(
          "span",
          null,
          "Think the whole movie through before writing it (a slower start, a better-built movie)",
        ),
      ),
      h(
        "label",
        { class: "check" },
        h("input", {
          type: "checkbox",
          name: "plan_paced",
          checked: () => s().plan_paced ?? true,
          onChange: (e: Event) => set("plan_paced", (e.target as HTMLInputElement).checked),
        }),
        h(
          "span",
          null,
          "Time each moment in the plan (a clip runs as long as its moments; off: the plan gives each clip a length)",
        ),
      ),
    ),
    ...modelPickers(f, MOVIE_MODELS),
    ...sizePickers(f, false),
    h(
      "p",
      { class: "muted small" },
      "Higher resolution makes every clip slower to make. Reference pictures are made at this size too.",
    ),
    saveSettingsButton(f),
  );
}
