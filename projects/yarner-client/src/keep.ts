// "Keep generating while I'm away". A story: a block of hours (up to 12) in which it's
// filled out in the background (a block ends when its time is up, or yarner restarts: the
// key is only ever in memory). A movie: made in the background until it's done. Started
// or stopped from its home, Setup or the Queue.

import { StoryApi, type FilmView, type SetupView, type StoryInfo } from "./api.ts";
import type { Editor } from "./source.ts";
import { h, onCleanup, signal, toast } from "./ui.ts";

/** Block lengths offered (hours); 12 at most. */
export const KEEP_HOURS = [1, 2, 4, 8, 12];

/** A movie's setup: who and what has no reference picture yet (a movie needs one of
 *  each: a voice goes to the video model only with a picture). */
export function unpictured(v: SetupView): string[] {
  return v.kind === "movie" ? v.objects.filter((o) => o.refs.length === 0).map((o) => o.name) : [];
}

export function needPicturesNote(names: string[]): string {
  return `Every cast member, place and thing needs a reference picture (a voice goes to the video model only with a picture). Still without one: ${names.join(", ")}.`;
}

function left(secs: number): string {
  const m = Math.max(1, Math.round(secs / 60));
  return m < 60 ? `${m} min` : `${Math.floor(m / 60)} h ${String(m % 60).padStart(2, "0")} min`;
}

function mmss(secs: number): string {
  const s = Math.max(0, Math.round(secs));
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
}

/** A movie: made in the background until it's done, between the lengths asked for. */
export function movieKeep(
  edit: Editor,
  info: () => Promise<StoryInfo>,
  /** Run before starting (the setup form saves its edits). */
  before: () => Promise<void> = async () => {},
): Node {
  const running = signal(false);
  const film = signal<FilmView | null>(null);
  const shortest = signal(4);
  const longest = signal(6);
  const api = edit instanceof StoryApi ? edit : null;
  const refresh = async () => {
    try {
      const i = await info();
      running.set(!!i.keep_until_done);
      if (api) film.set(await api.film());
    } catch {
      /* shown again on the next tick */
    }
  };
  edit.setup().then(
    (v) => {
      shortest.set(v.settings.min_minutes ?? 4);
      longest.set(v.settings.max_minutes ?? 6);
    },
    () => {},
  );
  void refresh();
  const tick = window.setInterval(() => void refresh(), 15_000);
  onCleanup(() => clearInterval(tick));
  const start = async () => {
    try {
      await before();
      // The lengths first: the film is paced to them.
      const v = await edit.setup();
      const missing = unpictured(v);
      if (missing.length) {
        toast(needPicturesNote(missing), "error");
        return;
      }
      const lo = Math.min(shortest(), longest());
      const hi = Math.max(shortest(), longest());
      if (v.settings.min_minutes !== lo || v.settings.max_minutes !== hi) {
        await edit.setSettings({ ...v.settings, min_minutes: lo, max_minutes: hi }, null);
      }
      await edit.keep(0, true);
      toast(`Making the movie in the background, ${lo} to ${hi} minutes long.`);
      await refresh();
    } catch (err) {
      toast((err as Error).message, "error");
    }
  };
  const stop = async () => {
    try {
      await edit.keep(0);
      toast("Stopped making the movie.");
      await refresh();
    } catch (err) {
      toast((err as Error).message, "error");
    }
  };
  const minutes = (sig: typeof shortest, name: string) =>
    h("input", {
      type: "number",
      name,
      min: 0.5,
      max: 120,
      step: 0.5,
      style: "width: 5em",
      value: () => String(sig()),
      onChange: (e: Event) => {
        const n = Number((e.target as HTMLInputElement).value);
        sig.set(Number.isFinite(n) ? Math.min(120, Math.max(0.5, n)) : sig.peek());
      },
    });
  return h("div", { class: "keep" }, () => {
    const f = film();
    const made = f ? `${mmss(f.made_secs)} made${f.ended ? ", written to its end" : ""}` : "";
    if (running()) {
      return [
        h(
          "span",
          { class: "keep-state" },
          `Making the whole movie, nobody needs to watch: ${made}.`,
        ),
        h("button", { name: "keep-stop", onClick: () => void stop() }, "Stop"),
      ];
    }
    return [
      h("span", { class: "keep-state" }, "Make the whole movie now, unattended,"),
      minutes(shortest, "movie-min"),
      h("span", null, "to"),
      minutes(longest, "movie-max"),
      h("span", null, "minutes long"),
      h("button", { name: "keep-start", onClick: () => void start() }, "Make it"),
      h(
        "small",
        { class: "muted" },
        `${made ? `${made}. ` : ""}Writes and films every clip by itself until the movie is done (or yarner restarts), then stops. Watch it as it's made, or later.`,
      ),
    ];
  });
}

/** A story: filled out in the background for a block of hours. */
export function storyKeep(
  edit: Editor,
  info: () => Promise<StoryInfo>,
  /** Run before starting (the setup form saves its edits). */
  before: () => Promise<void> = async () => {},
): Node {
  // Seconds left when last asked, and when that was (it counts down here meanwhile).
  const until = signal<number | null>(null);
  const now = signal(Date.now());
  const hours = signal(KEEP_HOURS[KEEP_HOURS.length - 1]);
  const refresh = () =>
    info().then(
      (i) => until.set(i.keep_secs ? Date.now() + i.keep_secs * 1000 : null),
      () => {},
    );
  void refresh();
  const tick = window.setInterval(() => {
    now.set(Date.now());
    const u = until.peek();
    if (u !== null && Date.now() >= u) void refresh();
  }, 30_000);
  onCleanup(() => clearInterval(tick));
  const set = async (hrs: number) => {
    try {
      if (hrs) await before();
      await edit.keep(hrs);
      toast(hrs ? `Generating in the background for ${hrs} h.` : "Background generation stopped.");
      await refresh();
    } catch (err) {
      toast((err as Error).message, "error");
    }
  };
  return h("div", { class: "keep" }, () => {
    const u = until();
    const running = u !== null && u > now();
    return [
      h(
        "span",
        { class: "keep-state" },
        running
          ? `Generating in the background: ${left((u - now()) / 1000)} left.`
          : "Keep generating while I'm away:",
      ),
      h(
        "select",
        {
          name: "keep-hours",
          onChange: (e: Event) => hours.set(Number((e.target as HTMLSelectElement).value)),
        },
        KEEP_HOURS.map((n) =>
          h("option", { value: n, selected: n === hours.peek() }, `${n} hour${n === 1 ? "" : "s"}`),
        ),
      ),
      h(
        "button",
        { name: "keep-start", onClick: () => void set(hours.peek()) },
        // Not just "Start": next to the story's own Start, that read as starting the story.
        running ? "Restart the clock" : "Generate in the background",
      ),
      running
        ? h("button", { name: "keep-stop", onClick: () => void set(0) }, "Stop generating")
        : null,
      running
        ? null
        : h(
            "small",
            { class: "muted" },
            "Fills the story out while you're away. Ends when the time is up or yarner restarts.",
          ),
    ];
  });
}
