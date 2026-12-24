// Movie home: watch it (from where you were, or from the start), watch & edit, set it up,
// have it made in the background, download it, export, lock. A movie's own screen: it
// shares nothing a viewer sees with a story's home.

import type { FilmView, StoryInfo } from "../api.ts";
import { movieKeep } from "../keep.ts";
import type { Nav } from "../main.ts";
import type { Source } from "../source.ts";
import { action, h, onCleanup, signal, toast, untrack } from "../ui.ts";
import { openExport } from "./export.ts";
import {
  AUTHOR,
  authorPlay,
  finishedToggle,
  freshPlay,
  openDelete,
  openNewFromSetup,
  PLAYER,
} from "./home.ts";

function mmss(secs: number): string {
  const s = Math.max(0, Math.round(secs));
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
}

/** How far the movie is made, in a line. */
function madeLine(f: FilmView | null): string {
  if (!f || !f.clips.length) return "Not started yet.";
  const clips = `${f.clips.length} clip${f.clips.length > 1 ? "s" : ""}`;
  if (f.ended && f.made_secs >= f.planned_secs - 0.5)
    return `Done: ${mmss(f.made_secs)}, ${clips}.`;
  return f.planned_secs > 0
    ? `${mmss(f.made_secs)} of ${mmss(f.planned_secs)} made so far (${clips}).`
    : `${mmss(f.made_secs)} made so far (${clips}).`;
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
  onCleanup(src.subscribe(null, (m) => m.type === "error" && toast(m.message, "error")));

  const watchFromStart = async () => {
    nav.go({ to: "play", play: await freshPlay(src) });
  };

  return h("div", { class: "home" }, h("div", { class: "home-shade" }), () => {
    const i = info();
    if (!i) return h("div", { class: "home-card" }, h("p", { class: "muted" }, "Opening..."));
    return untrack(() => movieCard(src, nav, i, film, watchFromStart));
  });
}

function movieCard(
  src: Source,
  nav: Nav,
  i: StoryInfo,
  film: () => FilmView | null,
  watchFromStart: () => Promise<void>,
): Node {
  const watching = i.plays.find((x) => x.name === PLAYER && x.path.length > 0);
  return h(
    "div",
    { class: "home-card" },
    h("p", { class: "eyebrow" }, "yarner · movie"),
    h("h1", { class: "story-title" }, i.title || "Untitled"),
    h("p", { class: "muted", name: "made" }, () => madeLine(film())),
    h(
      "div",
      { class: "menu" },
      watching
        ? h(
            "button",
            {
              class: "menu-item primary",
              title: "Carry on watching where you left off",
              onClick: () => nav.go({ to: "play", play: watching.id }),
            },
            "Continue watching",
          )
        : null,
      action(watching ? "Watch from the start" : "Watch the movie", watchFromStart, {
        class: watching ? "menu-item" : "menu-item primary",
        title: "Watch from the first clip",
      }),
      src.edit
        ? action(
            "Watch & edit",
            async () => nav.go({ to: "play", play: await authorPlay(src), edit: true }),
            {
              class: "menu-item",
              title: "Watch with the editing tools: make clips again, change the setup",
            },
          )
        : null,
      src.edit
        ? h("button", { class: "menu-item", onClick: () => nav.go({ to: "setup" }) }, "Setup")
        : null,
      src.filmUrl
        ? h(
            "a",
            {
              class: "menu-item",
              name: "download",
              href: src.filmUrl(i.plays.find((p) => p.name === AUTHOR)?.id ?? null),
              download: `${i.title || "movie"}.mp4`,
              title: "The clips made so far, joined into one video file",
            },
            "Download",
          )
        : null,
      src.edit
        ? h(
            "button",
            { class: "menu-item", onClick: () => openExport(src, i.title, "movie") },
            "Export",
          )
        : null,
      src.edit
        ? h(
            "button",
            {
              class: "menu-item",
              title: "Start over in a new movie with this one's setup (this one stays)",
              onClick: () => openNewFromSetup(src, nav, i.title, "movie"),
            },
            "New movie from this setup",
          )
        : null,
      src.kind === "server"
        ? h(
            "button",
            {
              class: "menu-item",
              title: "Back to your list (this one stays open)",
              onClick: () => nav.go({ to: "title" }),
            },
            "All stories and movies",
          )
        : null,
      src.edit ? finishedToggle(src.edit, i, "movie") : null,
      h("button", { class: "menu-item", onClick: () => void nav.lock() }, "Lock"),
      src.edit
        ? h(
            "button",
            {
              class: "menu-item danger",
              onClick: () => openDelete(src, nav, i.title, "movie"),
            },
            "Delete movie",
          )
        : null,
    ),
    src.edit ? movieKeep(src.edit, () => src.info()) : null,
  );
}
