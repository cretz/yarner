// App shell: the open story (its handle lives in sessionStorage only) and the screen router.
// Routes live in the location hash and carry ids only, never story content.

import { checkServer, onLocked, StoryApi } from "./api.ts";
import { movieScreen } from "./play/movie.ts";
import { playScreen } from "./play/play.ts";
import { clearThumbs } from "./map.ts";
import { dropCovers, exitCovers, leave, menuButton } from "./menu.ts";
import { problemsNotice } from "./problems.ts";
import type { Kind } from "./api.ts";
import { chatScreen } from "./screens/chat.ts";
import { chatHomeScreen, chatSetupScreen } from "./screens/chat-setup.ts";
import { homeScreen } from "./screens/home.ts";
import { movieHomeScreen } from "./screens/movie-home.ts";
import { movieSetupScreen } from "./screens/movie-setup.ts";
import { radioHomeScreen, radioScreen, radioSetupScreen } from "./screens/radio.ts";
import { setupScreen } from "./screens/setup.ts";
import { titleScreen } from "./screens/title.ts";
import { applyTextSize } from "./look.ts";
import type { Source } from "./source.ts";
import { h, signal, untrack } from "./ui.ts";

export type Route =
  | { to: "title"; msg?: string }
  | { to: "home" }
  | { to: "setup" }
  /** The game screen. `edit`: with the editing panel open. */
  | { to: "play"; play: string; edit?: boolean };

export interface Nav {
  go(r: Route): void;
  /** Make a story the open one (after unlock / create / import). */
  open(handle: string, then?: Route): void;
  /** Open a read-only story (a story file played in the browser). */
  openSource(s: Source, then?: Route): void;
  /** Lock the story and go back to the title screen. */
  lock(): Promise<void>;
  /** Say where this screen is now in the address (nothing is rebuilt). */
  mark(r: Route): void;
  readonly src: Source | null;
  readonly at: Route;
  /** The game screen last open: where every other place exits to. */
  readonly game: GameRoute | null;
}
export type GameRoute = Extract<Route, { to: "play" }>;

applyTextSize();

const KEY = "yarner.handle";
let src: Source | null = null;
let game: GameRoute | null = null;
const route = signal<Route>({ to: "title" });

function hashOf(r: Route): string {
  return r.to === "play"
    ? `#/${r.edit ? "edit" : "play"}/${r.play}`
    : r.to === "title"
      ? "#/"
      : `#/${r.to}`;
}

function parseHash(): Route {
  const [, a, b] = location.hash.split("/");
  if (a === "play" && b) return { to: "play", play: b };
  if (a === "edit" && b) return { to: "play", play: b, edit: true };
  if (a === "setup") return { to: "setup" };
  if (a === "home") return { to: "home" };
  // "#/" is the story list, also after a refresh (2026-11-21 alpha: a refresh there
  // jumped back into the last story).
  return { to: "title" };
}

const nav: Nav = {
  get src() {
    return src;
  },
  get at() {
    return route.peek();
  },
  get game() {
    return game;
  },
  mark(r) {
    if (location.hash !== hashOf(r)) history.replaceState(null, "", hashOf(r));
  },
  go(r) {
    if (r.to !== "title" && !src) r = { to: "title" };
    if (location.hash !== hashOf(r)) history.pushState(null, "", hashOf(r));
    if (r.to === "play") game = { to: "play", play: r.play };
    route.set(r);
  },
  open(handle, then = { to: "home" }) {
    sessionStorage.setItem(KEY, handle);
    // On the story list from now on (handles only), however it was opened.
    try {
      const list: string[] = JSON.parse(sessionStorage.getItem("yarner.opened") ?? "[]");
      if (!list.includes(handle))
        sessionStorage.setItem("yarner.opened", JSON.stringify([...list, handle]));
    } catch {
      /* storage off: the list lasts until a refresh */
    }
    src = new StoryApi(handle);
    game = null;
    nav.go(then);
  },
  openSource(s, then = { to: "home" }) {
    sessionStorage.removeItem(KEY);
    src = s;
    game = null;
    nav.go(then);
  },
  async lock() {
    const s = src;
    forget();
    nav.go({ to: "title" });
    await s?.lock().catch(() => {});
  },
};

function forget() {
  const handle = sessionStorage.getItem(KEY);
  sessionStorage.removeItem(KEY);
  // Locked means forgotten: off the story list, and no place kept for it.
  try {
    const list: string[] = JSON.parse(sessionStorage.getItem("yarner.opened") ?? "[]");
    const left = list.filter((h) => h !== handle);
    if (left.length) sessionStorage.setItem("yarner.opened", JSON.stringify(left));
    else sessionStorage.removeItem("yarner.opened");
    for (const k of Object.keys(sessionStorage))
      if (k.startsWith("yarner.line.")) sessionStorage.removeItem(k);
  } catch {
    /* storage off: nothing kept anyway */
  }
  // A read-only story only lives in this tab: closing it frees its memory.
  if (src?.kind === "bundle") void src.lock();
  src = null;
  game = null;
  dropCovers();
  clearThumbs();
}

onLocked((handle) => {
  // Another story on the list locked (left idle and locked by the server): it leaves
  // the list; the story open here stays open (2026-12-05: a probe of a stale story on
  // the list forgot the movie being watched).
  if (handle && handle !== sessionStorage.getItem(KEY)) {
    try {
      const list: string[] = JSON.parse(sessionStorage.getItem("yarner.opened") ?? "[]");
      sessionStorage.setItem("yarner.opened", JSON.stringify(list.filter((h) => h !== handle)));
    } catch {
      /* storage off: nothing kept anyway */
    }
    return;
  }
  if (!src) return;
  forget();
  nav.go({
    to: "title",
    msg: "The story was locked. Enter its passphrase to open it again.",
  });
});

addEventListener("popstate", () => {
  // Back, with the menu or a place over the screen: that's what closes.
  if (exitCovers()) return history.pushState(null, "", hashOf(route.peek()));
  nav.go(src ? parseHash() : { to: "title" });
});

function screen(r: Route): Node {
  if (r.to === "title" || !src) return titleScreen(nav, r.to === "title" ? r.msg : undefined);
  const s = src;
  // A story and a movie are different things: each has its own screens.
  if (r.to === "setup" && s.edit)
    return byKind(s, {
      story: () => setupScreen(s, nav),
      movie: () => movieSetupScreen(s, nav),
      radio: () => radioSetupScreen(s, nav),
      chat: () => chatSetupScreen(s, nav),
    });
  if (r.to === "play")
    return byKind(s, {
      story: () => playScreen(s, r.play, nav, !!r.edit),
      movie: () => movieScreen(s, r.play, nav, !!r.edit),
      radio: () => radioScreen(s, r.play),
      // (The place is one of its chats.)
      chat: () => chatScreen(s, nav, r.play),
    });
  return byKind(s, {
    story: () => homeScreen(s, nav),
    movie: () => movieHomeScreen(s, nav),
    radio: () => radioHomeScreen(s, nav),
    chat: () => chatHomeScreen(s, nav),
  });
}

/** What the open project is (asked once per project). */
const kinds = new WeakMap<Source, Promise<Kind>>();
function kindOf(s: Source): Promise<Kind> {
  let k = kinds.get(s);
  if (!k) {
    k = s.info().then(
      (v) => v.kind ?? "story",
      () => "story" as Kind,
    );
    kinds.set(s, k);
  }
  return k;
}

/** Go there, what's typed on this screen saved first. */
async function leaveTo(r: Route) {
  await leave();
  nav.go(r);
}

/** The screen for the open project's kind (nothing until it's known). */
function byKind(s: Source, screens: Record<Kind, () => Node>): Node {
  const kind = signal<Kind | null>(null);
  void kindOf(s).then(kind.set);
  return h("div", { class: "contents" }, () => {
    const k = kind();
    if (!k) return null;
    return untrack(() => {
      return [
        screens[k](),
        menuButton(s, nav, k),
        problemsNotice(s, () => void leaveTo({ to: "setup" })),
      ];
    });
  });
}

async function start() {
  void checkServer();
  const handle = sessionStorage.getItem(KEY);
  if (handle) {
    const s = new StoryApi(handle);
    try {
      await s.info();
      src = s;
      nav.go(parseHash());
    } catch {
      forget();
      nav.go({ to: "title" });
    }
  } else nav.go({ to: "title" });
  document.getElementById("app")!.append(
    h("div", { class: "app" }, () => {
      const r = route();
      return untrack(() => screen(r));
    }),
  );
}

void start();
