// A chat scenario's home (its chats, and a new one) and its setup: the situation, who the
// reader is, who they chat with, how, and what makes its pictures, videos and voices.

import type { ChatEntry, HowOften, SetupView, Settings, StoryApi, StoryInfo } from "../api.ts";
import { pausedBanner } from "../gpu.ts";
import type { Nav } from "../main.ts";
import { entries, homeName, onScreen, pageBar } from "../menu.ts";
import type { Editor, Source } from "../source.ts";
import { action, fmtDate, h, onCleanup, signal, toast, untrack, when, type Signal } from "../ui.ts";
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

const report = (e: unknown) => toast(e instanceof Error ? e.message : String(e), "error");

/** Start a chat and go there. */
export async function startChat(src: Source, nav: Nav) {
  const { id } = await (src.edit as StoryApi).newChat("");
  nav.go({ to: "play", play: id });
}

export function chatHomeScreen(src: Source, nav: Nav): Node {
  const info = signal<StoryInfo | null>(null);
  const chats = signal<ChatEntry[] | null>(null);
  src.info().then(info.set, report);
  const load = () => (src.edit as StoryApi).chats().then(chats.set, report);
  void load();
  let timer = 0;
  onCleanup(
    src.subscribe(null, (m) => {
      if (m.type !== "chat" && m.type !== "resync") return;
      clearTimeout(timer);
      timer = window.setTimeout(load, 200);
    }),
  );
  const row = (c: ChatEntry) =>
    h(
      "button",
      {
        class: "chat-row",
        "data-chat": c.id,
        onClick: () => nav.go({ to: "play", play: c.id }),
      },
      h(
        "span",
        { class: "chat-row-top" },
        h("strong", null, c.name),
        h("span", { class: "muted small" }, fmtDate(c.at)),
      ),
      h("span", { class: "muted small chat-row-last" }, c.last || "Nothing written yet"),
    );
  return h(
    "div",
    { class: "place" },
    pageBar(src, nav, "chat", homeName("chat")),
    h("div", { class: "home" }, h("div", { class: "home-shade" }), () => {
      const i = info();
      if (!i) return h("div", { class: "home-card" }, h("p", { class: "muted" }, "Opening..."));
      return untrack(() =>
        h(
          "div",
          { class: "home-card" },
          h("p", { class: "eyebrow" }, "yarner · chat"),
          h("h1", { class: "story-title" }, i.title || "Untitled"),
          action("New chat", () => startChat(src, nav), {
            class: "primary new-chat",
            title: "Start one from the setup as it is now",
          }),
          h("div", { class: "chat-rows" }, () => {
            const list = chats();
            if (!list) return null;
            return list.length
              ? list.map(row)
              : h("p", { class: "muted small" }, "No chats yet. Each one you start is kept.");
          }),
          h("div", { class: "menu" }, entries(src, nav, i, "chat")),
        ),
      );
    }),
  );
}

const CHAT_MODELS: ModelField[] = [
  ["text_model", "Text model (writes everyone)", (m) => m.kind === "text"],
  [
    "image_model",
    "Picture model (nobody with a picture in it)",
    (m) => m.kind === "image" && !m.min_refs,
  ],
  [
    "image_edit_model",
    "Picture model with references (people, the live picture)",
    (m) => m.kind === "image" && m.max_refs > 0,
  ],
  [
    "video_model",
    "Video model (nobody with a picture in it)",
    (m) => m.kind === "video" && !m.min_refs,
  ],
  ["video_ref_model", "Video model with references", (m) => m.kind === "video" && m.max_refs > 0],
  [
    "voice_model",
    "Voice model (speaks in a clip's voice)",
    (m) => !!m.audio?.speech && m.audio.clone,
  ],
  [
    "voice_design_model",
    "Voice design model (a voice from a description)",
    (m) => !!m.audio?.speech && m.audio.instruct,
  ],
];

export function chatSetupScreen(src: Source, nav: Nav): Node {
  const ed = src.edit!;
  const setup = signal<SetupView | null>(null);
  const info = signal<StoryInfo | null>(null);
  const reload = () => ed.setup(null).then(setup.set, report);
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
  onScreen({ leave: saveSetup });
  const start = async () => {
    await saveSetup();
    await startChat(src, nav);
  };
  return h(
    "div",
    { class: "place" },
    pageBar(
      src,
      nav,
      "chat",
      "Setup",
      action("Start a chat", start, { class: "primary", name: "start" }),
    ),
    h(
      "div",
      { class: "page setup chat-setup" },
      pausedBanner(),
      () => {
        const i = info();
        return i ? untrack(() => titleField(ed, i)) : null;
      },
      () => (setup() ? null : h("p", { class: "muted" }, "Loading...")),
      when(setup, () => body(ed, src, setup as Signal<SetupView>, reload)),
      action("Start a new chat", start, { class: "primary", name: "start-below" }),
    ),
  );
}

function body(
  ed: Editor,
  src: Source,
  setup: Signal<SetupView>,
  reload: () => Promise<unknown>,
): Node[] {
  const text = (id: string) => setup.peek().prompts.find((p) => p.id === id)?.text ?? "";
  const card = (title: string, about: string, ...inside: Node[]) =>
    h(
      "section",
      { class: "card" },
      h("h2", null, title),
      h("p", { class: "muted small" }, about),
      inside,
    );
  return [
    h(
      "p",
      { class: "muted small", name: "applies-note" },
      "Chats you start from now on use this. Ones you have already keep what they started with (bring one up to date from the ☰ menu inside it).",
    ),
    card(
      "The situation",
      "Where things stand as a chat starts: the backstory, what's going on, how everyone knows each other. No plot or goal needed: you take it from there.",
      promptField(
        ed,
        "story",
        text("story"),
        6,
        "You moved in across the hall last week. Tonight the power went out in the whole building…",
      ),
    ),
    card(
      "You",
      "What they call you, and who you are to them.",
      promptField(ed, "you_name", text("you_name"), 1, "Your name here"),
      promptField(ed, "you", text("you"), 3, "New in town, plays the cello, terrible at replying"),
    ),
    objectsCard(ed, src, setup, reload, {
      title: "Who you chat with",
      about:
        "One, or several for a group chat. Who they are, how they talk, what they'd never do: all of it shapes how they answer. Give them pictures to look like themselves, and a voice to be heard.",
      add: "Add someone",
      movie: false,
    }),
    untrack(() => chatSettingsCard(ed, setup.peek().settings)),
    card(
      "Visual style",
      "How pictures and videos should look.",
      promptField(ed, "style", text("style"), 2, "Phone photos, natural light, a little grain"),
    ),
    directionsCard(ed, setup, reload, {
      about: "Anything else they should be written by.",
      example: "e.g. Messages are short; nobody uses emoji.",
    }),
    untrack(() => modelsCard(ed, setup.peek().settings)),
  ];
}

/** How the chat goes. */
function chatSettingsCard(ed: Editor, initial: Settings): Node {
  const s = signal<Settings>({ ...initial });
  // Saved as it's changed (with the models as they were last saved, the other card's).
  const set = (change: Partial<Settings>) => {
    s.update((x) => ({ ...x, ...change }));
    Object.assign(initial, change);
    ed.setSettings({ ...initial }, null).catch(report);
  };
  const check = (key: keyof Settings, label: string, about: string) =>
    h(
      "label",
      { class: "check" },
      h("input", {
        type: "checkbox",
        name: key,
        checked: () => !!s()[key],
        onChange: (e: Event) => set({ [key]: (e.target as HTMLInputElement).checked }),
      }),
      h("span", null, label, h("small", { class: "muted" }, ` ${about}`)),
    );
  const often = (key: "chat_pictures" | "chat_videos", label: string, usual: HowOften) =>
    h(
      "label",
      null,
      label,
      h(
        "select",
        {
          name: key,
          onChange: (e: Event) => set({ [key]: (e.target as HTMLSelectElement).value }),
        },
        (
          [
            ["asked", "Only when I ask"],
            ["rarely", "Rarely"],
            ["sometimes", "Now and then"],
            ["often", "Often"],
          ] as const
        ).map(([k, words]) =>
          h("option", { value: k, selected: (initial[key] ?? usual) === k }, words),
        ),
      ),
    );
  return h(
    "section",
    { class: "card" },
    h("h2", null, "How you chat"),
    h(
      "div",
      { class: "kind-pick", role: "radiogroup" },
      (
        [
          ["texting", "Texting", "You write to each other from wherever you are."],
          ["in_person", "In person", "You're there with them: do things as well as say them."],
        ] as const
      ).map(([k, label, about]) =>
        h(
          "button",
          {
            type: "button",
            role: "radio",
            name: `style-${k}`,
            class: "kind-option",
            "class:on": () => (s().chat_style ?? "texting") === k,
            "aria-checked": () => String((s().chat_style ?? "texting") === k),
            onClick: () => set({ chat_style: k }),
          },
          h("strong", null, label),
          h("span", { class: "muted small" }, about),
        ),
      ),
    ),
    check(
      "photo_chat",
      "Photo chat",
      "A live picture of them above the messages, changing as things do. Each chat can switch it off.",
    ),
    check("chat_voices", "Voices", "What's said is spoken, by whoever has a voice."),
    check("they_start", "They write first", "when a chat starts."),
    check(
      "real_time",
      "Real time",
      "They know the time and how long you were away. Off: time stands still till you're back.",
    ),
    often("chat_pictures", "Pictures they send by themselves", "sometimes"),
    often("chat_videos", "Videos they send by themselves", "rarely"),
    h(
      "label",
      null,
      "Length of a video someone sends (seconds)",
      h("input", {
        type: "number",
        name: "chat_video_secs",
        min: 1,
        max: 15,
        value: String(initial.chat_video_secs ?? 5),
        onChange: (e: Event) => {
          const n = Number((e.target as HTMLInputElement).value);
          if (n) set({ chat_video_secs: Math.min(15, Math.max(1, n)) });
        },
      }),
    ),
  );
}

function modelsCard(ed: Editor, initial: Settings): Node {
  const f = settingsForm(
    {
      ...ed,
      // Only what this card shows: the rest as it was last saved.
      setSettings: (s: Settings) =>
        ed.setSettings(
          {
            ...s,
            chat_style: initial.chat_style,
            photo_chat: initial.photo_chat,
            chat_voices: initial.chat_voices,
            they_start: initial.they_start,
            real_time: initial.real_time,
            chat_video_secs: initial.chat_video_secs,
            chat_pictures: initial.chat_pictures,
            chat_videos: initial.chat_videos,
          },
          null,
        ),
    } as Editor,
    initial,
    keepUnsaved,
  );
  return h(
    "section",
    { class: "card" },
    h("h2", null, "Models and size"),
    ...modelPickers(f, CHAT_MODELS),
    ...sizePickers(f, true),
    saveSettingsButton(f),
  );
}
