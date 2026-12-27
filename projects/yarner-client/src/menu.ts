// Getting around. The game screen (a story being played, a movie or station playing) is
// where you are; the menu, from its button in the same corner everywhere, covers it and
// leads to every other place. Leaving any of them is always back to the game screen, never
// to the place before. While the menu or a place covers it, the game is paused and nothing
// of it shows. What's done to a project as a whole is on its home page.

import type { Kind, MapNode, StoryInfo } from "./api.ts";
import type { GameRoute, Nav } from "./main.ts";
import { openMap } from "./map.ts";
import { openPrefs, openSteer, openTextSize, readPrefs, type Prefs } from "./play/overlays.ts";
import { openQueue } from "./queue.ts";
import { openExport } from "./screens/export.ts";
import {
  AUTHOR,
  authorPlay,
  finishedToggle,
  freshPlay,
  openDelete,
  openLoad,
  openNewFromSetup,
  PLAYER,
} from "./screens/home.ts";
import type { Source } from "./source.ts";
import {
  action,
  h,
  modal,
  onCleanup,
  placeBar,
  signal,
  toast,
  untrack,
  type Cover,
  type Signal,
} from "./ui.ts";

/** What the screen now open brings to the menu. */
export interface Here {
  /** The playthrough on screen. */
  play?: string;
  /** Go to a screen picked on the map, on this very screen. */
  visit?: (n: MapNode, edit: boolean) => Promise<void>;
  /** Open the editing panel on it. */
  edit?: () => unknown;
  /** Back to just the game (the editing panel closed). */
  base?: () => void;
  /** The preferences this screen follows as they change. */
  prefs?: Signal<Prefs>;
  /** Before leaving it (a form's edits saved). */
  leave?: () => Promise<unknown>;
  /** What's done with just what is on it: first in the menu (a chat's own things). */
  items?: () => Node;
}
let here: Here = {};
/** Called by a screen as it's built. */
export function onScreen(x: Here) {
  here = x;
  onCleanup(() => {
    if (here === x) here = {};
  });
}

/** Save what's open on this screen, before leaving it. */
export const leave = async () => {
  await here.leave?.();
};

const WORDS: Record<
  Kind,
  { it: string; go: string; again: string; over: string; back: string; home: string }
> = {
  story: {
    it: "story",
    go: "Start",
    again: "Continue",
    over: "Start over",
    back: "Back to the story",
    home: "Story home",
  },
  movie: {
    it: "movie",
    go: "Watch the movie",
    again: "Continue watching",
    over: "Watch from the start",
    back: "Back to the movie",
    home: "Movie home",
  },
  radio: {
    it: "station",
    go: "Listen",
    again: "",
    over: "",
    back: "Back to the radio",
    home: "Station home",
  },
  chat: {
    it: "chat scenario",
    go: "",
    again: "",
    over: "",
    back: "Back to the chat",
    home: "All its chats",
  },
};

/** The playthrough last read, when no game screen has been open yet. */
const readingOf = (i: StoryInfo) =>
  i.plays.find((p) => p.name === PLAYER && p.path.length > 0) ??
  i.plays.find((p) => p.name === AUTHOR && p.path.length > 0);

/** The game screen there is to go to (none before it's started). Started is enough: its
 * first screen may still be in the making, or never have been opened. */
const gameOf = (nav: Nav, i: StoryInfo): GameRoute | null => {
  const r = readingOf(i) ?? i.plays.find((p) => p.name === PLAYER) ?? i.plays[0];
  return nav.game ?? (r ? { to: "play", play: r.id } : null);
};

/** Out of a place: to the game screen, or its home when there's no game to go to. */
async function toGame(src: Source, nav: Nav) {
  if (nav.at.to === "play") return here.base?.();
  // Opened from the home page with no game open: that's still where you are.
  if (nav.at.to === "home" && !nav.game) return;
  await here.leave?.();
  nav.go(nav.game ?? gameOf(nav, await src.info()) ?? { to: "home" });
}

// What covers the screen: the menu, or one place (another opened from the menu replaces it).

interface Open {
  close: () => void;
  /** Closed for something else to show, not left. */
  replaced: boolean;
}
let sheet: Open | null = null;
let place: Open | null = null;
/** The menu or a place covers the screen: the game under it holds still. */
export const covered = signal(false);
const isCovered = () => {
  covered.set(!!sheet || !!place);
  // Under the menu nothing shows, not even a message popping up.
  document.body.classList.toggle("menu-open", !!sheet);
};

function drop(o: Open | null) {
  if (!o) return;
  o.replaced = true;
  o.close();
}
/** Close whatever covers the screen, going nowhere. */
export function dropCovers() {
  drop(sheet);
  drop(place);
}
/** Close what's on top as its own button does; false when nothing covers the screen. */
export function exitCovers(): boolean {
  const top = sheet ?? place;
  top?.close();
  return !!top;
}

/** Open a place over the screen (before what it replaces goes, so the game never shows). */
function openPlace(src: Source, nav: Nav, kind: Kind, open: (cover: Cover) => (() => void) | null) {
  const me: Open = { close: () => {}, replaced: false };
  const close = open({
    lead: menuButton(src, nav, kind),
    onClose: () => {
      if (place === me) place = null;
      isCovered();
      if (!me.replaced) toGame(src, nav).catch((e: Error) => toast(e.message, "error"));
    },
  });
  if (!close) return;
  me.close = close;
  const before = place;
  place = me;
  drop(before);
  drop(sheet);
  isCovered();
}

/** The preferences, as the screen open now follows them. */
const prefsOf = async (src: Source) => here.prefs ?? signal(readPrefs(await src.prefs()));

/** The map: one, the same from wherever you are. What you pick is where the game goes. */
export async function goToMap(src: Source, nav: Nav, kind: Kind) {
  const play = here.play ?? gameOf(nav, await src.info())?.play ?? (await authorPlay(src));
  const [view, prefs] = await Promise.all([src.play(play), prefsOf(src)]);
  openPlace(src, nav, kind, (cover) =>
    openMap(src, play, {
      prefs,
      frame: view.frame,
      cover,
      pick: async (n, edit) => {
        if (here.visit) await here.visit(n, edit);
        else {
          if (src.edit) await src.edit.jump(play, n.id);
          else if (n.path_index != null) await src.rewind(play, n.path_index);
          else return;
          await here.leave?.();
          nav.go({ to: "play", play, edit });
        }
        if (edit) dropCovers();
      },
    }),
  );
}

const item = (label: string, run: () => Promise<unknown> | unknown, props = {}) =>
  action(label, run, { class: "menu-item", ...props });
const group = (name: string, ...items: (Node | null)[]) =>
  items.some(Boolean) ? h("div", { class: `menu-group ${name}` }, items) : null;

/** The menu: every place there is, the same list wherever it's opened. What needs the
 * story started is there before that too, and says so. */
function places(src: Source, nav: Nav, i: StoryInfo, kind: Kind): (Node | null)[] {
  const w = WORDS[kind];
  const ed = src.edit;
  const game = gameOf(nav, i);
  // (A station or a chat has no screens written ahead to edit.)
  const own = kind === "radio" || kind === "chat";
  const started = !!game || i.started;
  const later = started ? {} : { disabled: () => true, title: `Once the ${w.it} has been started` };
  const toPlay = async (edit: boolean) =>
    nav.go({ ...(game ?? { to: "play", play: await authorPlay(src) }), edit });
  // There first, then the covers go: what's under them never shows in between.
  const go = (run: () => Promise<unknown> | unknown) => async () => {
    await here.leave?.();
    await run();
    dropCovers();
  };
  return [
    here.items?.() ?? null,
    group(
      "go",
      !own || game
        ? item(
            w.back,
            go(() => (nav.at.to === "play" ? here.base?.() : toPlay(false))),
            { class: "menu-item primary", ...later },
          )
        : null,
    ),
    group(
      "places",
      ed && !own
        ? item(
            "Edit",
            go(() => (here.edit ? here.edit() : toPlay(true))),
            { title: "Change what's on screen, or how it goes on", ...later },
          )
        : null,
      kind === "story"
        ? item("Map", () => goToMap(src, nav, kind), {
            title: "Every screen so far, and the ways between them",
            ...later,
          })
        : null,
      ed && kind === "story"
        ? item("Steer", () => openPlace(src, nav, kind, (cover) => openSteer(src, cover)), {
            title: "Say where the story or its pictures should go from now on",
            ...(i.finished
              ? { disabled: () => true, title: "This story is marked finished" }
              : later),
          })
        : null,
      ed
        ? item(
            "Being made",
            () => {
              const play = here.play ?? i.plays.find((p) => p.name === AUTHOR)?.id ?? null;
              openPlace(src, nav, kind, (cover) => openQueue(src, kind, play, cover));
            },
            { title: "What's being made and lined up, pausing, making it while you're away" },
          )
        : null,
      kind === "story"
        ? item(
            "Preferences",
            async () => {
              const p = await prefsOf(src);
              openPlace(src, nav, kind, (cover) => openPrefs(src, p, cover));
            },
            { title: "Text speed, voices, sounds, volume and how screens look" },
          )
        : item("Text size", () => openPlace(src, nav, kind, (cover) => openTextSize(cover)), {
            title: "How large all text is, on this device",
          }),
      ed
        ? item(
            "Setup",
            go(() => nav.go({ to: "setup" })),
          )
        : null,
    ),
    group(
      "leave",
      item(
        w.home,
        go(() => nav.go({ to: "home" })),
        {
          name: "home",
          title: `Start over, export, delete and the rest of what's done to a ${w.it}`,
        },
      ),
      src.kind === "server"
        ? item(
            "All stories and movies",
            go(() => nav.go({ to: "title" })),
            { title: "Back to your list (this one stays open)" },
          )
        : null,
      item("Lock", () => nav.lock()),
    ),
  ];
}

/** The home page's own list: playing it, and what's done to it as a whole. */
export function entries(src: Source, nav: Nav, i: StoryInfo, kind: Kind): Node[] {
  const w = WORDS[kind];
  const ed = src.edit;
  // (A chat scenario's chats are listed on its home already.)
  const own = kind === "radio" || kind === "chat";
  const game = own ? null : gameOf(nav, i);
  const startOver = async () => {
    // Starting over drops where the reader is now (only saves keep it): ask first.
    if (
      readingOf(i)?.name === PLAYER &&
      kind === "story" &&
      !confirm("Start over from the beginning? Where you are now is lost unless you saved it.")
    )
      return;
    nav.go({ to: "play", play: await freshPlay(src) });
  };
  return [
    group(
      "go",
      kind === "radio"
        ? item(w.go, async () => nav.go({ to: "play", play: await authorPlay(src) }), {
            class: "menu-item primary",
          })
        : null,
      game
        ? item(w.again, () => nav.go(game), {
            class: "menu-item primary",
            title: "Carry on where you left off",
          })
        : null,
      !own
        ? item(game ? w.over : w.go, startOver, {
            class: game ? "menu-item" : "menu-item primary",
            title: "From the beginning",
          })
        : null,
      kind === "story"
        ? item("Load", () => openLoad(src, nav), { disabled: () => !i.saves.length })
        : null,
    ),
    group(
      "own",
      ed
        ? item(`New ${w.it} from this setup`, () => openNewFromSetup(src, nav, i.title, kind), {
            title: `Start over in a new ${w.it} with this one's setup (this one stays)`,
          })
        : null,
      src.filmUrl && kind === "movie"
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
      ed && !own ? item("Export", () => openExport(src, i.title, kind)) : null,
      ed && kind !== "chat" ? finishedToggle(ed, i, kind) : null,
      ed
        ? item(`Delete ${w.it}`, () => openDelete(src, nav, i.title, kind), {
            class: "menu-item danger",
          })
        : null,
    ),
  ].filter((x) => x != null);
}

/** Cover the screen with the menu at once; what's in it follows. */
function openMenu(src: Source, nav: Nav, kind: Kind) {
  if (sheet) return;
  const me: Open = { close: () => {}, replaced: false };
  const info = signal<StoryInfo | null>(null);
  me.close = modal(
    "Menu",
    () => () => {
      const i = info();
      return i
        ? untrack(() => [
            // (A chat's menu hides the chat: not even what it's called.)
            kind === "chat" ? null : h("p", { class: "menu-title" }, i.title || "Untitled"),
            h("nav", { class: "menu" }, places(src, nav, i, kind)),
          ])
        : null;
    },
    "menu-sheet",
    {
      onClose: () => {
        if (sheet === me) sheet = null;
        isCovered();
      },
    },
  );
  sheet = me;
  isCovered();
  src.info().then(info.set, (e: Error) => toast(e.message, "error"));
}

/** The menu's button, in the corner of every screen and place. */
export function menuButton(src: Source, nav: Nav, kind: Kind): Node {
  return h(
    "button",
    {
      class: "icon menu-button",
      name: "menu",
      title: "Menu: pauses, and leads everywhere",
      "aria-label": "Menu",
      onClick: (e: Event) => {
        e.stopPropagation();
        openMenu(src, nav, kind);
      },
    },
    "☰",
  );
}

/**
 * The bar of a page (Setup, the home): out of it is to the game screen, or to its home
 * before there is one. `start`: what begins it, shown only then.
 */
export function pageBar(
  src: Source,
  nav: Nav,
  kind: Kind,
  title: string,
  start: Node | null = null,
): Node {
  const game = signal<GameRoute | null | undefined>(nav.game ?? undefined);
  if (!nav.game)
    src.info().then(
      (i) => game.set(gameOf(nav, i)),
      () => game.set(null),
    );
  const out = async () => {
    const g = game.peek();
    await here.leave?.();
    nav.go(g ?? { to: "home" });
  };
  return placeBar(
    title,
    () => void out().catch((e: Error) => toast(e.message, "error")),
    h("span", { class: "start", hidden: () => game() !== null }, start),
    // (The home of one not started: there's nowhere to go out to.)
    { name: "exit", hidden: () => !game() && nav.at.to === "home" },
  );
}
/** The home page's name. */
export const homeName = (kind: Kind) => WORDS[kind].home;
