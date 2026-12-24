// A radio station: its home, its setup (the vibe, a recording it sounds like, how often
// songs come round again), and the player: the song playing, how you liked it before
// moving on, requests, and the whole library (play any song, delete one or many).

import type { RadioView, Reaction, Settings, SetupView, SongView, StoryInfo } from "../api.ts";
import type { Nav } from "../main.ts";
import type { Editor, Source } from "../source.ts";
import { action, h, modal, onCleanup, signal, toast, untrack, type Signal } from "../ui.ts";
import { authorPlay, finishedToggle, openDelete } from "./home.ts";
import { promptField } from "./setup.ts";

const report = (e: unknown) => toast(e instanceof Error ? e.message : String(e), "error");

/** "2:31" */
const mmss = (secs: number) => {
  const s = Math.max(0, Math.round(secs));
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
};

/** A station's home: listen, set it up, and the rest. */
export function radioHomeScreen(src: Source, nav: Nav): Node {
  const info = signal<StoryInfo | null>(null);
  src.info().then(info.set, report);
  return h("div", { class: "home" }, h("div", { class: "home-shade" }), () => {
    const i = info();
    if (!i) return h("div", { class: "home-card" }, h("p", { class: "muted" }, "Opening..."));
    return untrack(() =>
      h(
        "div",
        { class: "home-card" },
        h("p", { class: "eyebrow" }, "yarner radio"),
        h("h1", { class: "story-title" }, i.title || "Untitled"),
        h(
          "div",
          { class: "menu" },
          action("Listen", async () => nav.go({ to: "play", play: await authorPlay(src) }), {
            class: "menu-item primary",
          }),
          src.edit
            ? h("button", { class: "menu-item", onClick: () => nav.go({ to: "setup" }) }, "Setup")
            : null,
          src.edit ? finishedToggle(src.edit, i, "radio") : null,
          src.kind === "server"
            ? h(
                "button",
                { class: "menu-item", onClick: () => nav.go({ to: "title" }) },
                "All stories and movies",
              )
            : null,
          h("button", { class: "menu-item", onClick: () => void nav.lock() }, "Lock"),
          src.edit
            ? h(
                "button",
                {
                  class: "menu-item danger",
                  onClick: () => openDelete(src, nav, i.title, "radio"),
                },
                "Delete station",
              )
            : null,
        ),
      ),
    );
  });
}

/** Upload a recording; its media id. */
async function uploadAudio(ed: Editor, file: File, caption: string): Promise<string> {
  return (await ed.upload(file, caption, [])).id;
}

/** A station's setup: its vibe, the recording it sounds like, and its options. */
export function radioSetupScreen(src: Source, nav: Nav): Node {
  const ed = src.edit!;
  const setup = signal<SetupView | null>(null);
  ed.setup(null).then(setup.set, report);
  const save = async (change: Partial<Settings>) => {
    const v = setup.peek();
    if (!v) return;
    const settings = { ...v.settings, ...change };
    await ed.setSettings(settings, null);
    setup.set({ ...v, settings });
  };
  const num = (label: string, key: keyof Settings, min: number, max: number, hint: string) =>
    h(
      "label",
      { class: "field" },
      h("span", null, label),
      h("input", {
        type: "number",
        name: key,
        min,
        max,
        value: String(setup.peek()?.settings[key] ?? ""),
        onChange: (e: Event) => {
          const n = Number((e.target as HTMLInputElement).value);
          if (Number.isFinite(n))
            void save({ [key]: Math.min(max, Math.max(min, n)) }).catch(report);
        },
      }),
      h("span", { class: "muted small" }, hint),
    );
  return h(
    "div",
    { class: "setup radio-setup" },
    h(
      "div",
      { class: "setup-top" },
      h("button", { class: "link", onClick: () => nav.go({ to: "home" }) }, "← Station"),
      action("Listen", async () => nav.go({ to: "play", play: await authorPlay(src) }), {
        class: "primary",
      }),
    ),
    () => {
      const v = setup();
      if (!v) return h("p", { class: "muted" }, "Loading...");
      return untrack(() => {
        const s = v.settings;
        const vibe = v.prompts.find((p) => p.id === "story")?.text ?? "";
        const reference = s.station_reference;
        return h(
          "div",
          null,
          h(
            "section",
            { class: "card" },
            h("h2", null, "The vibe"),
            h(
              "p",
              { class: "muted small" },
              "What the station plays: the style, the mood, the era, the voices. Change it whenever you like: songs made from then on follow it.",
            ),
            promptField(
              ed,
              "story",
              vibe,
              5,
              "Rainy-night city pop, 80s Tokyo, neon on wet streets…",
            ),
          ),
          h(
            "section",
            { class: "card" },
            h("h2", null, "Its sound"),
            h(
              "p",
              { class: "muted small" },
              "A recording every song takes its sound after (its timbre, mix and performance, not its tune). Optional.",
            ),
            reference ? h("p", { class: "station-ref" }, "A recording is set.") : null,
            h("input", {
              type: "file",
              accept: "audio/*",
              name: "station-reference",
              onChange: async (e: Event) => {
                const f = (e.target as HTMLInputElement).files?.[0];
                if (!f) return;
                try {
                  await save({ station_reference: await uploadAudio(ed, f, "Station sound") });
                  toast("Songs made from now on take after it.");
                } catch (x) {
                  report(x);
                }
              },
            }),
            reference
              ? action("Remove it", () => save({ station_reference: null }), { class: "link" })
              : null,
          ),
          h(
            "section",
            { class: "card" },
            h("h2", null, "Songs"),
            num(
              "Longest song (seconds)",
              "song_secs",
              30,
              600,
              "The DJ picks each one's length up to this.",
            ),
            h(
              "label",
              { class: "check" },
              h("input", {
                type: "checkbox",
                name: "replay",
                checked: s.replay !== false,
                onChange: (e: Event) =>
                  void save({ replay: (e.target as HTMLInputElement).checked }).catch(report),
              }),
              " Play songs from the library again (never ones you didn't like)",
            ),
            num("One song in", "replay_every", 2, 20, "is from the library."),
            num("Not again within", "no_repeat", 1, 100, "songs."),
          ),
        );
      });
    },
  );
}

/** The player: the song playing, moving on (with a reaction), requests, the library. */
export function radioScreen(src: Source, playId: string, nav: Nav): Node {
  const ed = src.edit;
  const view = signal<RadioView | null>(null);
  const showLyrics = signal(false);
  const library = signal(false);
  let busy = false;
  const audio = h("audio", { class: "radio-audio", controls: true, preload: "auto" });
  let playing = "";
  const apply = (v: RadioView) => {
    view.set(v);
    const m = v.now?.ready ? v.now.media : "";
    if (m && m !== playing) {
      playing = m;
      audio.src = src.mediaUrl(m);
      void audio.play().catch(() => {});
    }
  };
  const load = () => ed?.radio(playId).then(apply, report);
  /** Asks the station for the next song (reacting as given); waiting, asks again on news. */
  const next = async (r?: Reaction) => {
    if (!ed || busy) return;
    busy = true;
    try {
      const out = await ed.radioNext(playId, r);
      apply(out.view);
      if (out.result.type === "ended") toast("That's every song there is.");
    } catch (e) {
      report(e);
    } finally {
      busy = false;
    }
  };
  /** Moving on asks how the song went first (moving on alone never says). */
  const askThenNext = () => {
    const now = view.peek()?.now;
    if (!now || now.reacted) return void next();
    modal(`How was "${now.title}"?`, (close) =>
      h(
        "div",
        { class: "reaction" },
        ...(
          [
            ["liked", "Liked it"],
            ["disliked", "Didn't like it"],
            ["no_opinion", "No opinion"],
          ] as [Reaction, string][]
        ).map(([r, label]) =>
          h(
            "button",
            {
              class: `reaction-${r}`,
              "data-reaction": r,
              onClick: () => {
                close();
                void next(r);
              },
            },
            label,
          ),
        ),
      ),
    );
  };
  audio.addEventListener("ended", askThenNext);
  void load();
  const unsub = src.subscribe(playId, () => {
    // Waiting for a song: ask again as soon as something is made.
    if (view.peek()?.waiting) void next();
    else void load();
  });
  onCleanup(() => {
    unsub();
    audio.pause();
  });
  const songRow = (s: SongView, select: Signal<Set<string>>, selecting: () => boolean) =>
    h(
      "li",
      {
        class: "song-row",
        "data-song": s.id,
        "class:playing": () => view()?.now?.id === s.id,
        onClick: () => {
          if (selecting()) {
            const n = new Set(select.peek());
            if (n.has(s.id)) n.delete(s.id);
            else n.add(s.id);
            select.set(n);
            return;
          }
          if (!s.ready || !ed) return;
          ed.radioPlay(playId, s.id).then((v) => {
            // Asked for by name: it plays from the start, even if it's the one on now.
            playing = "";
            apply(v);
          }, report);
          library.set(false);
        },
      },
      () =>
        selecting()
          ? h("input", { type: "checkbox", checked: () => select().has(s.id), tabIndex: -1 })
          : null,
      h(
        "div",
        { class: "song-text" },
        h("div", { class: "song-title" }, s.title),
        h("div", { class: "muted small" }, s.description),
      ),
      h(
        "div",
        { class: "song-meta muted small" },
        s.liked === true ? "♥ " : s.liked === false ? "✗ " : "",
        s.ready ? mmss(s.seconds) : s.failed ? "failed" : "making…",
      ),
    );
  const libraryPanel = () => {
    const select = signal<Set<string>>(new Set());
    const selecting = signal(false);
    return h(
      "div",
      { class: "library" },
      h(
        "div",
        { class: "library-top" },
        h("h2", null, () => `Library (${view()?.library.length ?? 0})`),
        h(
          "button",
          {
            class: "link select-toggle",
            onClick: () => {
              selecting.set(!selecting.peek());
              select.set(new Set());
            },
          },
          () => (selecting() ? "Done" : "Select"),
        ),
        () =>
          selecting()
            ? action(
                () => `Delete (${select().size})`,
                async () => {
                  const ids = [...select.peek()];
                  if (!ids.length || !ed) return;
                  if (
                    !confirm(
                      `Delete ${ids.length === 1 ? "this song" : `these ${ids.length} songs`} for good?`,
                    )
                  )
                    return;
                  const r = await ed.deleteSongs(ids);
                  toast(`Deleted ${r.deleted} ${r.deleted === 1 ? "song" : "songs"}.`);
                  select.set(new Set());
                  selecting.set(false);
                  await load();
                },
                { class: "danger delete-songs", disabled: () => !select().size },
              )
            : null,
        h("button", { class: "link", onClick: () => library.set(false) }, "Close"),
      ),
      h("ul", { class: "song-list" }, () =>
        (view()?.library ?? []).map((s) => songRow(s, select, selecting)),
      ),
    );
  };
  const requestBox = () => {
    const text = signal("");
    let file: File | null = null;
    return h(
      "form",
      {
        class: "request",
        onSubmit: async (e: Event) => {
          e.preventDefault();
          if (!ed || (!text.peek().trim() && !file)) return;
          try {
            const reference = file ? await uploadAudio(ed, file, "Request sound") : null;
            await ed.requestSong(text.peek(), reference);
            text.set("");
            toast("Requested: it plays next once it's made.");
            await load();
          } catch (x) {
            report(x);
          }
        },
      },
      h("input", {
        name: "request",
        placeholder: "Request a song…",
        value: () => text(),
        onInput: (e: Event) => text.set((e.target as HTMLInputElement).value),
      }),
      h("input", {
        type: "file",
        accept: "audio/*",
        name: "request-reference",
        title: "A recording it takes its sound after (optional)",
        onChange: (e: Event) => (file = (e.target as HTMLInputElement).files?.[0] ?? null),
      }),
      h("button", { type: "submit" }, "Request"),
    );
  };
  return h(
    "div",
    { class: "radio" },
    h(
      "div",
      { class: "radio-top" },
      h("button", { class: "link", onClick: () => nav.go({ to: "home" }) }, "← Station"),
      h("button", { class: "link open-library", onClick: () => library.set(true) }, "Library"),
    ),
    () => {
      const v = view();
      const now = v?.now;
      return h(
        "div",
        { class: "now-playing" },
        now
          ? h(
              "div",
              null,
              h("h1", { class: "song-title" }, now.title),
              h("p", { class: "muted" }, now.description),
              now.lyrics
                ? h(
                    "button",
                    { class: "link", onClick: () => showLyrics.set(!showLyrics.peek()) },
                    () => (showLyrics() ? "Hide lyrics" : "Lyrics"),
                  )
                : h("p", { class: "muted small" }, "Instrumental"),
              () => (showLyrics() && now.lyrics ? h("pre", { class: "lyrics" }, now.lyrics) : null),
            )
          : h(
              "p",
              { class: "muted" },
              v?.waiting ? "Making the first song…" : "Press Next to start.",
            ),
        v?.failing
          ? h(
              "p",
              { class: "notice failing" },
              `The last few songs failed, so no new ones are being made (${v.failing}). Request a song to try again.`,
            )
          : v?.waiting
            ? h("p", { class: "muted waiting" }, "Making the next song…")
            : null,
        v?.making.length
          ? h(
              "ul",
              { class: "making muted small" },
              v.making.slice(0, 3).map((m) => h("li", null, m)),
            )
          : null,
      );
    },
    audio,
    h(
      "div",
      { class: "radio-controls" },
      h("button", { class: "primary next-song", onClick: askThenNext }, "Next"),
    ),
    () => (view()?.finished ? null : requestBox()),
    () => (library() ? libraryPanel() : null),
  );
}
