// What failed, kept in view on every screen until it's dealt with: what it was, why, and
// what to do about it. (A message that went away after a few seconds left a story going on
// over black screens: 2026-12-25 alpha.)

import type { Problem } from "./api.ts";
import type { Source } from "./source.ts";
import { action, h, onCleanup, signal, untrack } from "./ui.ts";

const many = (n: number, what: string) =>
  what === "writing" ? "the writing" : n === 1 ? `a ${what}` : `${n} ${what}s`;

/** "2 pictures and a voice" of what's in `ps`. */
function said(ps: Problem[]): string {
  const by = new Map<string, number>();
  for (const p of ps) by.set(p.what, (by.get(p.what) ?? 0) + 1);
  const parts = [...by].map(([w, n]) => many(n, w));
  const text = parts.join(" and ");
  return text[0].toUpperCase() + text.slice(1);
}

/** The notice (nothing while all is well). `models`: to where the models are picked. */
export function problemsNotice(src: Source, models?: () => void): Node | null {
  const ed = src.edit;
  if (!ed) return null;
  const list = signal<Problem[]>([], (a, b) => JSON.stringify(a) === JSON.stringify(b));
  let gone = false;
  let timer = 0;
  const load = () => {
    timer = 0;
    ed.problems().then(
      (p) => {
        if (gone) return;
        list.set(p);
        // Trying again by itself isn't announced: looked at again while anything's up.
        if (p.length && !timer) timer = window.setTimeout(load, 4000);
      },
      () => {},
    );
  };
  const soon = () => {
    clearTimeout(timer);
    timer = window.setTimeout(load, 250);
  };
  load();
  const unsub = src.subscribe(null, (m) => {
    if (m.type !== "queue" && m.type !== "draft") soon();
  });
  onCleanup(() => {
    gone = true;
    clearTimeout(timer);
    unsub();
  });
  const act = (run: () => Promise<void>) => async () => {
    await run();
    load();
  };
  return h("div", { class: "problems" }, () => {
    const all = list();
    if (!all.length) return null;
    const stopped = all.filter((p) => p.stopped);
    const shown = stopped.length ? stopped : all;
    const why = [...new Set(shown.map((p) => p.why))].slice(0, 3);
    return untrack(() =>
      h(
        "section",
        {
          class: "problem",
          role: "alert",
          "data-stopped": String(!!stopped.length),
          onClick: (e: Event) => e.stopPropagation(),
        },
        h(
          "strong",
          null,
          stopped.length
            ? `${said(shown)} couldn't be made.`
            : `${said(shown)} failed. Trying again by itself…`,
        ),
        why.map((w) => h("p", { class: "problem-why" }, w)),
        stopped.length
          ? h("p", { class: "muted small" }, "Nothing more is made until you pick:")
          : null,
        h(
          "div",
          { class: "row wrap" },
          action(
            stopped.length > 1 ? "Try them all again" : stopped.length ? "Try again" : "Try now",
            act(() => ed.retryFailed()),
            { class: "primary", name: "problems-retry" },
          ),
          models
            ? h("button", { name: "problems-models", onClick: models }, "Change the model")
            : null,
          stopped.length && stopped.some((p) => p.what !== "song")
            ? action(
                stopped.length > 1 ? "Go on without them" : "Go on without it",
                act(() => ed.goWithoutFailed()),
                { name: "problems-without" },
              )
            : null,
        ),
      ),
    );
  });
}
