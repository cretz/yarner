// Watching a movie: its clips played back to back as one film, up to wherever they're
// made so far. Auto plays straight through; with auto off, each clip waits for a tap
// (step, like a story's screens). The bar is the film's map and its scrubber: one
// segment per clip (joined where a take carries on, a gap at each cut); tap or drag
// anywhere on it to go to that moment. In Watch & edit, Edit opens the same panel as a
// story's (this clip, its prompt, setup, settings, the queue).

import {
  takeUrl,
  type FilmClip,
  type FilmView,
  type Making,
  type PlayView,
  type QueueEntry,
  type Writing,
} from "../api.ts";
import type { Nav } from "../main.ts";
import type { Source } from "../source.ts";
import { batch, h, onCleanup, signal, toast, took, untrack, when } from "../ui.ts";
import { editPanel, queueWakeLock } from "./edit.ts";
import { ring } from "./play.ts";

function mmss(secs: number): string {
  const s = Math.max(0, Math.round(secs));
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
}

/** How long a scene's title shows at its start (ms). */
const TITLE_MS = 2500;

/** What's under way on a clip, in words ("filming clip 4, 42% · 3 min"). */
function makingText(m: Making, n: number): string {
  const what =
    m.stage === "writing"
      ? `Writing clip ${n}`
      : m.stage === "filming"
        ? `Filming clip ${n}`
        : `Clip ${n} waits its turn`;
  const pct = m.progress != null ? `, ${Math.round(m.progress * 100)}%` : "";
  return `${what}${pct} · ${took(m.secs)}`;
}

export function movieScreen(src: Source, playId: string, nav: Nav, withEdit = false): Node {
  const ed = withEdit ? src.edit : null;
  const film = signal<FilmView | null>(null);
  /** The clip on screen (its index in the film). */
  const at = signal(0);
  // Auto or step: kept with the story's prefs (nothing in the browser).
  const auto = signal(true);
  let prefs: Record<string, unknown> = {};
  src
    .prefs()
    .then((p) => {
      prefs = p && typeof p === "object" ? (p as Record<string, unknown>) : {};
      if (typeof prefs.movie_auto === "boolean") auto.set(prefs.movie_auto);
    })
    .catch(() => {});
  const setAuto = (on: boolean) => {
    auto.set(on);
    prefs = { ...prefs, movie_auto: on };
    src.setPrefs(prefs).catch(() => {});
  };
  const playing = signal(false);
  /** Waiting at a clip not made yet. */
  const waiting = signal(false);
  const time = signal(0);
  /** A scene's title, shown briefly as its first clip starts. */
  const title = signal<string | null>(null);
  let titleTimer = 0;
  const hideTitle = () => {
    clearTimeout(titleTimer);
    title.set(null);
  };

  // Edit (Watch & edit only): the story's panel, over the paused film.
  const editing = signal(false);
  queueWakeLock(editing);
  const view = signal<PlayView | null>(null);
  const queue = signal<QueueEntry[]>([]);
  const writing = signal<Writing | null>(null);
  const setupTick = signal(0);

  const clip = (i = at()): FilmClip | null => film()?.clips[i] ?? null;
  const ready = (c: FilmClip | null) => !!c && c.status === "ready" && !!c.media;
  const urlOf = (c: FilmClip) => takeUrl(src.mediaUrl(c.media!), c.tries);

  // Two players: the next clip loads in the hidden one, then they swap (no gap at a cut).
  const mk = () =>
    h("video", {
      class: "film-video",
      playsInline: true,
      preload: "auto",
    }) as HTMLVideoElement;
  const players = [mk(), mk()];
  let front = 0;
  const shown = () => players[front];
  const behind = () => players[1 - front];

  function load(v: HTMLVideoElement, c: FilmClip | null) {
    const want = c && ready(c) ? urlOf(c) : "";
    if (v.dataset.src === want) return;
    v.dataset.src = want;
    if (want) v.src = want;
    else v.removeAttribute("src");
  }

  /** Play was pressed before the clip on screen was loaded: it plays once it is. */
  let wantPlay = false;

  /** Show clip `i` from `offset` seconds into it (and load the one after it behind). */
  function show(i: number, play: boolean, offset = 0) {
    const c = clip(i);
    if (i !== at()) hideTitle();
    at.set(i);
    if (c) time.set(c.start + offset);
    if (!ready(c)) {
      waiting.set(true);
      shown().pause();
      return;
    }
    waiting.set(false);
    // Already loaded behind: swap to it.
    if (behind().dataset.src === urlOf(c!)) front = 1 - front;
    else load(shown(), c);
    players.forEach((v, k) => v.classList.toggle("on", k === front));
    behind().pause();
    load(behind(), clip(i + 1));
    shown().currentTime = offset;
    if ((play || wantPlay) && !editing()) {
      wantPlay = false;
      void shown()
        .play()
        .catch(() => playing.set(false));
    }
  }

  async function refresh() {
    try {
      const f = await src.film(playId);
      film.set(f);
      // Caught up with the making: carry on once the clip waited for is made.
      if (waiting() && ready(clip())) {
        show(at(), auto() || playing());
        void moveTo(at());
      } else if (!waiting()) load(behind(), clip(at() + 1));
      // A new take of the clip on screen: shown from the start.
      const c = clip();
      if (c && ready(c) && shown().dataset.src && shown().dataset.src !== urlOf(c)) {
        load(shown(), c);
        if (playing())
          void shown()
            .play()
            .catch(() => {});
      }
      if (editing()) await loadView();
    } catch (e) {
      toast(String(e), "error");
    }
  }

  /** Where the playthrough is (for Edit), back to what's left if part of it was deleted. */
  async function loadView(): Promise<PlayView> {
    let v = await src.play(playId);
    if (v.deleted != null) v = await src.toRemaining(playId);
    view.set(v);
    return v;
  }

  /** Move the playthrough onto clip `i` (the server keeps where you are). */
  async function moveTo(i: number) {
    const f = film();
    const c = f?.clips[i];
    if (!c) return;
    try {
      if (ed) await ed.jump(playId, c.beat);
      else {
        const v: PlayView = await src.play(playId);
        if (i < v.depth) await src.rewind(playId, i);
        else for (let k = v.depth; k <= i; k++) await src.advance(playId);
      }
    } catch {
      /* the server keeps the place it has */
    }
  }

  async function next() {
    const f = film();
    if (!f) return;
    const i = at() + 1;
    if (i >= f.clips.length) {
      playing.set(false);
      if (f.ended) toast("The end.");
      else {
        at.set(i);
        waiting.set(true);
      }
      return;
    }
    show(i, auto() || playing());
    void src.advance(playId).catch(() => {});
  }

  for (const v of players) {
    v.addEventListener("ended", () => {
      if (v !== shown()) return;
      if (auto()) void next();
      else playing.set(false);
    });
    v.addEventListener("timeupdate", () => {
      if (v === shown() && !scrubbing) time.set((clip()?.start ?? 0) + v.currentTime);
    });
    v.addEventListener("play", () => v === shown() && playing.set(true));
    v.addEventListener("pause", () => v === shown() && !v.ended && playing.set(false));
    // A scene's title: only as its first clip starts playing, and only for a moment.
    v.addEventListener("playing", () => {
      const c = clip();
      if (v !== shown() || !c?.label || v.currentTime > 0.5) return;
      clearTimeout(titleTimer);
      title.set(c.label);
      titleTimer = window.setTimeout(() => title.set(null), TITLE_MS);
    });
  }

  // Start where the playthrough is (its first clip when it hasn't started).
  void (async () => {
    let v = await src.play(playId);
    if (v.deleted != null) v = await src.toRemaining(playId);
    if (!v.beat) v = (await src.advance(playId)).view;
    await refresh();
    const i = Math.max(0, film()?.clips.findIndex((c) => c.beat === v.beat?.id) ?? 0);
    show(i, false);
  })();

  const unsub = src.subscribe(playId, (m) => {
    if (m.type === "queue") {
      batch(() => (queue.set(m.jobs), writing.set(m.writing ?? null)));
      // How far the clip being made is (the ring and the bar follow it).
      schedule();
      return;
    }
    if (m.type === "setup" || m.type === "resync") setupTick.update((x) => x + 1);
    if (m.type === "beat" || m.type === "media" || m.type === "resync" || m.type === "setup")
      schedule();
  });
  let timer: ReturnType<typeof setTimeout> | null = null;
  const schedule = () => {
    if (timer) return;
    timer = setTimeout(() => {
      timer = null;
      void refresh();
    }, 800);
  };
  onCleanup(() => {
    unsub();
    if (timer) clearTimeout(timer);
    clearTimeout(titleTimer);
    players.forEach((v) => v.pause());
  });

  const previous = () => {
    show(Math.max(0, at() - 1), playing());
    void moveTo(at());
  };

  const toggle = () => {
    // Not loaded yet (the film is still being asked for): played as soon as it is.
    if (!shown().getAttribute("src")) {
      wantPlay = !wantPlay;
      return;
    }
    if (waiting()) return;
    if (shown().paused)
      void shown()
        .play()
        .catch(() => {});
    else shown().pause();
  };

  const openEdit = async () => {
    shown().pause();
    hideTitle();
    editing.set(true);
    await moveTo(at());
    await loadView().catch(() => {});
  };

  // Seeking: tap or drag on the bar goes to that moment of that clip.
  let scrubbing = false;
  let scrubFrom = 0;
  let wasPlaying = false;
  /** The clip and the seconds into it under `x` (by the segments as drawn). */
  const pointAt = (bar: HTMLElement, x: number): [number, number] | null => {
    const f = film();
    const segs = [...bar.querySelectorAll<HTMLElement>(".seg")];
    if (!f || !segs.length) return null;
    let i = segs.findIndex((s) => x < s.getBoundingClientRect().right + 1.5);
    if (i < 0) i = segs.length - 1;
    const r = segs[i].getBoundingClientRect();
    const frac = r.width > 0 ? Math.min(1, Math.max(0, (x - r.left) / r.width)) : 0;
    const c = f.clips[i];
    // Never quite the very end (that would end the clip and move on).
    return [i, Math.min(frac * c.seconds, Math.max(0, c.seconds - 0.05))];
  };
  const scrubTo = (bar: HTMLElement, x: number) => {
    const p = pointAt(bar, x);
    if (!p) return;
    const [i, off] = p;
    if (i !== at()) show(i, false, off);
    else if (ready(clip())) shown().currentTime = off;
    time.set((clip()?.start ?? 0) + off);
  };
  const bar = () => {
    const f = film();
    if (!f || !f.clips.length) return h("div", { class: "film-bar" });
    const total = Math.max(
      f.planned_secs,
      f.clips.reduce((a, c) => a + c.seconds, 0),
    );
    return h(
      "div",
      { class: "film-bar" },
      f.clips.map((c, i) =>
        h(
          "button",
          {
            class: () =>
              [
                "seg",
                c.status,
                c.join === "continue" ? "joined" : "",
                c.redoing ? "redoing" : "",
                c.making ? "making" : "",
                i === at() ? "here" : "",
              ]
                .filter(Boolean)
                .join(" "),
            style: `flex-grow:${c.seconds}`,
            title: `${mmss(c.start)} ${c.label ? `[${c.label}] ` : ""}${c.what}`,
            "data-clip": String(i),
          },
          // Here: how far into it. Being made: how far that is.
          h("i", {
            class: "fill",
            style: () => {
              const p =
                i === at()
                  ? (time() - c.start) / Math.max(0.1, c.seconds)
                  : (c.making?.progress ?? 0);
              return `width:${Math.round(Math.min(1, Math.max(0, p)) * 100)}%`;
            },
          }),
        ),
      ),
      h("span", {
        class: "rest",
        style: `flex-grow:${Math.max(0, total - f.clips.reduce((a, c) => a + c.seconds, 0))}`,
      }),
    );
  };

  const scrub = h(
    "div",
    {
      class: "film-scrub",
      onPointerdown: (e: PointerEvent) => {
        e.stopPropagation();
        const bar = e.currentTarget as HTMLElement;
        bar.setPointerCapture(e.pointerId);
        scrubbing = true;
        scrubFrom = at();
        wasPlaying = playing();
        shown().pause();
        scrubTo(bar, e.clientX);
      },
      onPointermove: (e: PointerEvent) => {
        if (scrubbing) scrubTo(e.currentTarget as HTMLElement, e.clientX);
      },
      onPointerup: (e: PointerEvent) => {
        if (!scrubbing) return;
        scrubbing = false;
        scrubTo(e.currentTarget as HTMLElement, e.clientX);
        if (at() !== scrubFrom) void moveTo(at());
        if ((wasPlaying || auto()) && !waiting())
          void shown()
            .play()
            .catch(() => {});
      },
      onPointercancel: () => {
        scrubbing = false;
      },
      onClick: (e: Event) => e.stopPropagation(),
    },
    () => bar(),
  );

  /** What's being made now: the first clip under way, else the next one written. */
  const underWay = (): { making: Making; n: number } | null => {
    const f = film();
    if (!f) return null;
    const i = f.clips.findIndex((c) => c.making);
    if (i >= 0) return { making: f.clips[i].making!, n: i + 1 };
    return f.next ? { making: f.next, n: f.clips.length + 1 } : null;
  };

  /** The wait at a clip not made yet: what it's waiting on and how far that is. */
  const waitNote = (): { text: string; progress?: number | null } => {
    const f = film();
    const i = at();
    if (f?.unpictured?.length)
      return {
        text: `Waiting for a reference picture of ${f.unpictured.join(", ")} (in Setup): a voice goes to the video model only with a picture.`,
      };
    if (f?.ended && i >= f.clips.length - 1 && ready(clip())) return { text: "The end." };
    if (src.kind === "bundle") return { text: "Not made when this file was saved." };
    const c = f?.clips[i];
    const m = c ? c.making : f?.next;
    if (m) return { text: `${makingText(m, i + 1)}…`, progress: m.progress ?? null };
    if (c?.status === "failed")
      return { text: `Clip ${i + 1} couldn't be filmed${ed ? " (film it again from Edit)" : ""}.` };
    return {
      text: c ? `Clip ${i + 1} is next to be filmed…` : `Clip ${i + 1} is next to be written…`,
    };
  };

  const node = h(
    "div",
    { class: "play film", "class:editing": editing, onClick: toggle },
    h("div", { class: "film-frame" }, players),
    () =>
      waiting()
        ? untrack(() =>
            h(
              "div",
              { class: "film-wait" },
              () => {
                const w = waitNote();
                return w.progress !== undefined
                  ? h(
                      "div",
                      { class: "film-wait-ring" },
                      ring(() => waitNote().progress),
                    )
                  : null;
              },
              h("p", null, () => waitNote().text),
            ),
          )
        : null,
    () => {
      const t = title();
      return t ? h("div", { class: "film-scene" }, t) : null;
    },
    h(
      "div",
      { class: "film-hud", onClick: (e: Event) => e.stopPropagation() },
      scrub,
      h(
        "div",
        { class: "row" },
        h("button", { class: "ghost", onClick: () => nav.go({ to: "home" }) }, "Back"),
        h("button", { class: "ghost", onClick: previous }, "◀"),
        h("button", { class: "ghost", onClick: toggle }, () => (playing() ? "Pause" : "Play")),
        h("button", { class: "ghost", onClick: () => void next() }, "▶"),
        h(
          "label",
          { class: "check" },
          h("input", {
            type: "checkbox",
            checked: () => auto(),
            onChange: (e: Event) => setAuto((e.target as HTMLInputElement).checked),
          }),
          h("span", null, "Auto"),
        ),
        h("span", { class: "muted small grow" }, () => {
          const f = film();
          if (!f) return "";
          return `${mmss(time())} · made ${mmss(f.made_secs)} of up to ${mmss(f.planned_secs)}${f.ended ? " (to the end)" : ""}`;
        }),
        ed
          ? h(
              "button",
              {
                class: "ghost",
                name: "film-edit",
                title: "Edit (pauses the film)",
                onClick: () => void openEdit(),
              },
              "Edit",
            )
          : null,
        src.filmUrl
          ? h(
              "a",
              {
                class: "button ghost",
                href: src.filmUrl(playId),
                download: "movie.mp4",
              },
              "Download",
            )
          : null,
      ),
      // What's being made right now (while watching what's made so far).
      () => {
        const u = underWay();
        if (!u || src.kind === "bundle") return null;
        return untrack(() =>
          h(
            "div",
            { class: "film-making muted small" },
            ring(() => underWay()?.making.progress ?? null),
            h("span", null, () => {
              const x = underWay();
              return x ? makingText(x.making, x.n) : "";
            }),
          ),
        );
      },
    ),
    when(
      () => editing() && !!ed,
      () =>
        editPanel({
          edit: ed!,
          info: () => src.info(),
          play: playId,
          view,
          load: async (p) => {
            const v = await p;
            view.set(v);
            schedule();
            return v;
          },
          queue,
          writing,
          setupTick,
          close: () => {
            editing.set(false);
            schedule();
          },
          movie: true,
          where: () => {
            const f = film();
            const c = clip();
            if (!f || !c) return null;
            const s = Math.round(c.start);
            const scene = f.clips
              .slice(0, at() + 1)
              .reverse()
              .find((x) => x.label)?.label;
            return `Clip ${at() + 1} of ${f.clips.length}${f.ended ? "" : "+"} · at ${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}${scene ? ` · ${scene}` : ""}`;
          },
        }),
    ),
  );
  return node;
}
