// How the app looks on this device: two plain numbers in this browser, nothing of a
// story's, and nothing at all until one is changed.

import { signal } from "./ui.ts";

function kept(key: string, usual: number, min: number, max: number) {
  const ok = (n: number) => (Number.isFinite(n) && n > 0 ? Math.min(max, Math.max(min, n)) : usual);
  let first = usual;
  try {
    first = ok(Number(localStorage.getItem(key)));
  } catch {
    // No storage here: as usual, and changes last until the page goes.
  }
  const now = signal(first);
  return {
    get: now,
    set(n: number) {
      now.set(ok(n));
      try {
        localStorage.setItem(key, String(now.peek()));
      } catch {
        // (As above.)
      }
    },
  };
}

/** The size of all text, in percent. */
export const textSize = kept("yarner.text-size", 100, 70, 150);
/** The most of the screen's height a chat's live picture takes, in percent. */
export const liveHeight = kept("yarner.live-height", 44, 5, 80);

export function applyTextSize() {
  document.documentElement.style.setProperty("--text-size", String(textSize.get() / 100));
}
