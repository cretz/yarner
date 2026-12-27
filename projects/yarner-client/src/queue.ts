// What's being made and lined up next, the same for stories, movies and stations: opened
// from the menu, from any screen. With it: what failed, pausing (the GPU given back) and
// making it on while you're away.

import type { Kind, QueueEntry, Writing } from "./api.ts";
import { gpuControl } from "./gpu.ts";
import { movieKeep, storyKeep } from "./keep.ts";
import { problemsNotice } from "./problems.ts";
import type { Source } from "./source.ts";
import { batch, each, h, modal, onCleanup, signal, type Cover } from "./ui.ts";

/** Keep the screen on while the queue is open and in view (watching the work go by on a
 * phone, the screen went dark). A browser that won't (an untrusted certificate, no
 * support) is fine. */
function stayAwake(): void {
  type Sentinel = { release(): Promise<void> };
  const wl = (navigator as unknown as { wakeLock?: { request(t: "screen"): Promise<Sentinel> } })
    .wakeLock;
  if (!wl) return;
  let held: Sentinel | null = null;
  let open = true;
  const drop = () => {
    void held?.release().catch(() => {});
    held = null;
  };
  // The browser lets go by itself when the page is hidden: asked again on return.
  const ask = () => {
    if (!open || document.visibilityState !== "visible") return;
    wl.request("screen").then(
      (s) => {
        drop();
        held = s;
        if (!open) drop();
      },
      () => {},
    );
  };
  ask();
  document.addEventListener("visibilitychange", ask);
  onCleanup(() => {
    open = false;
    document.removeEventListener("visibilitychange", ask);
    drop();
  });
}

/** `play`: whose place the work is told from ("the next screen"). */
export function openQueue(src: Source, kind: Kind, play: string | null, cover: Cover): () => void {
  const ed = src.edit;
  if (!ed) return () => {};
  return modal(
    "Being made",
    () => {
      stayAwake();
      const jobs = signal<QueueEntry[]>([]);
      const writing = signal<Writing | null>(null);
      const got = (x: { jobs: QueueEntry[]; writing?: Writing | null }) =>
        batch(() => (jobs.set(x.jobs), writing.set(x.writing ?? null)));
      ed.queue().then(got, () => {});
      onCleanup(src.subscribe(play, (m) => m.type === "queue" && got(m)));
      const info = () => src.info();
      return h(
        "div",
        { class: "queue-panel" },
        problemsNotice(src),
        gpuControl(),
        kind === "movie" ? movieKeep(ed, info) : kind === "story" ? storyKeep(ed, info) : null,
        queueList(kind, jobs, writing),
      );
    },
    "wide",
    cover,
  );
}

function queueList(kind: Kind, queue: () => QueueEntry[], writing: () => Writing | null): Node {
  const clock = (x: number) => {
    const t = Math.round(x);
    return `${Math.floor(t / 60)}:${String(t % 60).padStart(2, "0")}`;
  };
  const kindWord = (k: QueueEntry["kind"]) =>
    k === "image" ? "picture" : k === "video" ? "video" : k === "text" ? "writing" : "job";
  const row = (j: QueueEntry) =>
    h(
      "li",
      { "class:running": j.running, "class:lined": !!j.lined },
      h(
        "div",
        { class: "q-head" },
        h("span", { class: "q-label" }, j.label ?? kindWord(j.kind)),
        h(
          "span",
          { class: "q-time" },
          j.running
            ? (j.progress != null ? `${Math.round(j.progress * 100)}% · ` : "") +
                (j.secs != null ? clock(j.secs) : "")
            : j.lined
              ? "waiting for a slot"
              : `in line${j.secs != null ? ` · ${clock(j.secs)}` : ""}`,
        ),
      ),
      h(
        "div",
        { class: "q-meta muted" },
        `${kindWord(j.kind)} · priority ${j.priority}`,
        j.priority >= 1000 ? h("span", { class: "badge warn" }, "you're waiting") : null,
      ),
      j.running
        ? h(
            "div",
            { class: "q-bar", "class:unknown": j.progress == null },
            h("div", {
              style: `width:${Math.round((j.progress ?? 0) * 100)}%`,
            }),
          )
        : null,
    );
  const sent = () => queue().filter((j) => !j.lined);
  const lined = () => queue().filter((j) => j.lined);
  return h(
    "section",
    null,
    () => (queue().length ? null : h("p", { class: "muted small" }, "Idle: nothing to make.")),
    () => (sent().length ? h("h3", null, "Being made") : null),
    h("ul", { class: "queue" }, each(sent, row)),
    () => (lined().length ? h("h3", null, "Lined up next") : null),
    h("ul", { class: "queue" }, each(lined, row)),
    () => {
      const w = writing();
      if (!w || kind !== "story") return null;
      const s = (x: number) => `${x < 10 ? x.toFixed(1) : Math.round(x)}s`;
      return h(
        "p",
        { class: "muted small", "data-writing": "" },
        `Beats take about ${s(w.wall_secs)}, first line after ${s(w.first_line_secs)}; ` +
          `${Math.round(w.resumed * 100)}% continued from cache (last ${w.samples}).`,
      );
    },
    h("p", { class: "muted small" }, "Updates every couple of seconds."),
  );
}
