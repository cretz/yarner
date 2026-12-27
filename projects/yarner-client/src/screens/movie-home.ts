// Movie home: how much of it is made, watching it, and what's done to it as a whole.

import type { FilmView, StoryInfo } from "../api.ts";
import { movieKeep } from "../keep.ts";
import type { Nav } from "../main.ts";
import { entries, homeName, pageBar } from "../menu.ts";
import type { Source } from "../source.ts";
import { h, onCleanup, signal, toast, untrack } from "../ui.ts";
import { AUTHOR } from "./home.ts";

function mmss(secs: number): string {
  const s = Math.max(0, Math.round(secs));
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
}

/** How far the movie is made, in a line. */
function madeLine(f: FilmView | null): string {
  if (!f || !f.clips.length) return "Not started yet.";
  const clips = `${f.clips.length} clip${f.clips.length > 1 ? "s" : ""}`;
  const made =
    f.ended && f.made_secs >= f.planned_secs - 0.5
      ? `Done: ${mmss(f.made_secs)}, ${clips}.`
      : f.planned_secs > 0
        ? `${mmss(f.made_secs)} of ${mmss(f.planned_secs)} made so far (${clips}).`
        : `${mmss(f.made_secs)} made so far (${clips}).`;
  return f.short_of
    ? `${made} That's shorter than the ${mmss(f.short_of)} you asked for: its story didn't fill more. Ask for more to happen in Setup, or start over.`
    : made;
}

export function movieHomeScreen(src: Source, nav: Nav): Node {
  const info = signal<StoryInfo | null>(null);
  const film = signal<FilmView | null>(null);
  const reload = async () => {
    const i = await src.info();
    info.set(i);
    // The film as the author has it (the one made in the background).
    const author = i.plays.find((p) => p.name === AUTHOR);
    film.set(await src.film(author?.id ?? null).catch(() => null));
  };
  reload().catch((e: Error) => toast(e.message, "error"));
  // Being connected counts as attending the movie (it stays unlocked).
  onCleanup(src.subscribe(null, () => {}));

  return h(
    "div",
    { class: "place" },
    pageBar(src, nav, "movie", homeName("movie")),
    h("div", { class: "home" }, h("div", { class: "home-shade" }), () => {
      const i = info();
      if (!i) return h("div", { class: "home-card" }, h("p", { class: "muted" }, "Opening..."));
      return untrack(() => movieCard(src, nav, i, film));
    }),
  );
}

function movieCard(src: Source, nav: Nav, i: StoryInfo, film: () => FilmView | null): Node {
  return h(
    "div",
    { class: "home-card" },
    h("p", { class: "eyebrow" }, "yarner · movie"),
    h("h1", { class: "story-title" }, i.title || "Untitled"),
    h("p", { class: "muted", name: "made" }, () => madeLine(film())),
    h("div", { class: "menu" }, entries(src, nav, i, "movie")),
    src.edit ? movieKeep(src.edit, () => src.info()) : null,
  );
}
