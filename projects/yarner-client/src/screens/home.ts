// Story home: playing it, what's done to it as a whole, and what those open. Playing keeps
// no hidden place: where you are lasts until you leave, unless you save it.

import type { Kind, StoryInfo } from "../api.ts";
import { storyKeep } from "../keep.ts";
import { slotGrid } from "../play/overlays.ts";
import type { Nav } from "../main.ts";
import { entries, homeName, pageBar } from "../menu.ts";
import type { Editor, Source } from "../source.ts";
import { action, h, modal, onCleanup, signal, toast, untrack, type Signal } from "../ui.ts";
import { forgetStory } from "./title.ts";

/** The playthrough a player plays in (started fresh each time, or from a save). */
export const PLAYER = "Player";
/** The author's place while building (resumed where they left off). */
export const AUTHOR = "Author";

/** A new player playthrough at the beginning (the previous one, never saved, goes). */
export async function freshPlay(src: Source): Promise<string> {
  for (const p of await src.plays())
    if (p.name === PLAYER) await src.deletePlay(p.id).catch(() => {});
  return (await src.newPlay(PLAYER)).id;
}

/** The author's playthrough (made the first time). */
export async function authorPlay(src: Source): Promise<string> {
  const p = (await src.plays()).find((x) => x.name === AUTHOR);
  return p?.id ?? (await src.newPlay(AUTHOR)).id;
}

export function homeScreen(src: Source, nav: Nav): Node {
  const info = signal<StoryInfo | null>(null);
  const reload = async () => info.set(await src.info());
  reload().catch((e: Error) => toast(e.message, "error"));
  // Being connected counts as attending the story (it stays unlocked).
  onCleanup(src.subscribe(null, () => {}));

  return h(
    "div",
    { class: "place" },
    pageBar(src, nav, "story", homeName("story")),
    h("div", { class: "home" }, h("div", { class: "home-shade" }), () => {
      const i = info();
      if (!i) return h("div", { class: "home-card" }, h("p", { class: "muted" }, "Opening..."));
      return untrack(() => homeCard(src, nav, i));
    }),
  );
}

function homeCard(src: Source, nav: Nav, i: StoryInfo): Node {
  return h(
    "div",
    { class: "home-card" },
    h("p", { class: "eyebrow" }, "yarner · story"),
    h("h1", { class: "story-title" }, i.title || "Untitled"),
    h(
      "p",
      { class: "muted" },
      i.saves.length
        ? i.saves.length === 1
          ? "1 save"
          : `${i.saves.length} saves`
        : "No saves yet",
      i.started ? "" : ". The story hasn't started yet.",
    ),
    h("div", { class: "menu" }, entries(src, nav, i, "story")),
    src.edit ? storyKeep(src.edit, () => src.info()) : null,
  );
}

/**
 * Mark it finished (nothing new is written or made: unwritten choices stay shut, what's
 * written is still painted), or carry on.
 */
export function finishedToggle(ed: Editor, i: StoryInfo, kind: Kind): Node {
  const on = signal(!!i.finished);
  return action(
    () => (on() ? (kind !== "story" ? "Carry on making it" : "Carry on writing") : "Mark finished"),
    async () => {
      const next = !on();
      await ed.setFinished(next);
      on.set(next);
      toast(
        next
          ? `Marked finished: nothing new is ${kind !== "story" ? "made" : "written"}.`
          : `Not finished any more: it's ${kind !== "story" ? "made" : "written"} on.`,
      );
    },
    {
      class: "menu-item finished-toggle",
      title: () =>
        on()
          ? `Go on ${kind !== "story" ? "making" : "writing"} it`
          : `Stop ${kind !== "story" ? "making" : "writing"} anything new: it ends where it's ${kind !== "story" ? "made" : "written"}`,
    },
  );
}

/** What's said of each kind when copying or deleting one. */
const WORDS: Record<Kind, { copied: string; gone: string }> = {
  story: {
    copied:
      "A fresh story that starts with this one's setup: the story and style prompts, every character and place with their pictures, and the settings. Nothing written or played comes along, and this story stays as it is.",
    gone: "every beat, picture, video and save",
  },
  movie: {
    copied:
      "A fresh movie that starts with this one's setup: what it's about, its style, the whole cast with their pictures and voices, and the settings. No clips come along, and this movie stays as it is.",
    gone: "every clip and its plan",
  },
  radio: {
    copied:
      "A fresh station with this one's vibe, its recording and its settings. No songs come along, and this station stays as it is.",
    gone: "every song in its library",
  },
  chat: {
    copied:
      "A fresh chat scenario with this one's setup: the situation, who you are, everyone with their pictures and voices, and the settings. No chats come along, and this scenario stays as it is.",
    gone: "every chat, picture and video",
  },
};

/**
 * A new, empty story or movie (the same kind) with this one's setup: prompts, cast and
 * their pictures, settings. What was made from it stays here.
 */
export function openNewFromSetup(src: Source, nav: Nav, title: string, kind: Kind) {
  const name = signal(title ? `${title} (new)` : "");
  const pass = signal("");
  const confirm = signal("");
  const problem = () =>
    pass().length < 8
      ? "Use at least 8 characters."
      : pass() !== confirm()
        ? "The passphrases don't match."
        : null;
  const field = (label: string, s: Signal<string>, attrs: Record<string, unknown>) =>
    h(
      "label",
      null,
      label,
      h("input", {
        ...attrs,
        value: () => s(),
        onInput: (e: Event) => s.set((e.target as HTMLInputElement).value),
      }),
    );
  modal(`New ${kind === "chat" ? "chat scenario" : kind} from this setup`, (close) =>
    h(
      "form",
      { class: "form", onSubmit: (e: Event) => e.preventDefault() },
      h("p", null, WORDS[kind].copied),
      field("Title", name, { name: "copy-title", placeholder: "Untitled" }),
      field("Passphrase", pass, {
        type: "password",
        name: "copy-passphrase",
        autocomplete: "new-password",
      }),
      field("Confirm passphrase", confirm, {
        type: "password",
        name: "copy-confirm",
        autocomplete: "new-password",
      }),
      h(
        "p",
        { class: "muted small" },
        `Use this ${kind}'s passphrase to keep both in one list. Forget it and the new ${kind} is gone for good.`,
      ),
      () =>
        pass() || confirm() ? h("p", { class: "muted small" }, problem() ?? "Looks good.") : null,
      action(
        `Create ${kind}`,
        async () => {
          const r = await src.edit!.newFromSetup(name().trim() || "Untitled", pass());
          close();
          toast(`New ${kind} made from this setup.`);
          nav.open(r.handle, { to: "setup" });
        },
        { class: "primary", type: "submit", disabled: () => !!problem() },
      ),
    ),
  );
}

/** Delete the story or movie: its passphrase, typed again, confirms it. */
export function openDelete(src: Source, nav: Nav, title: string, kind: Kind) {
  const pass = signal("");
  modal(`Delete ${kind}`, (close) =>
    h(
      "form",
      {
        class: "form",
        onSubmit: (e: Event) => e.preventDefault(),
      },
      h(
        "p",
        null,
        `This deletes "${title || "Untitled"}" for good: ${WORDS[kind].gone}. There is no undo.`,
      ),
      h(
        "label",
        null,
        "Its passphrase, to confirm",
        h("input", {
          type: "password",
          name: "delete-passphrase",
          autocomplete: "off",
          value: () => pass(),
          onInput: (e: Event) => pass.set((e.target as HTMLInputElement).value),
        }),
      ),
      action(
        "Delete for good",
        async () => {
          const handle = sessionStorage.getItem("yarner.handle");
          await src.edit!.deleteStory(pass());
          if (handle) forgetStory(handle);
          close();
          toast(
            kind === "movie"
              ? "Movie deleted."
              : kind === "radio"
                ? "Station deleted."
                : kind === "chat"
                  ? "Chat scenario deleted."
                  : "Story deleted.",
          );
          await nav.lock();
        },
        { class: "danger", type: "submit", disabled: () => !pass() },
      ),
    ),
  );
}

/** Saves list for the home screen: loading one continues its playthrough. */
export function openLoad(src: Source, nav: Nav) {
  modal(
    "Load",
    (close) =>
      slotGrid(src, "load", async (_slot, s) => {
        if (!s) return;
        // Played on from the save, in a fresh player playthrough.
        const play = await freshPlay(src);
        await src.load(s.id, play);
        close();
        nav.go({ to: "play", play });
      }),
    "wide",
  );
}
