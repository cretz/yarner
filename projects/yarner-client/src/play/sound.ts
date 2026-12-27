// Voices and sounds on the play screen. A line's voice plays as the line shows, and the
// next line (or moving on) cuts it. A sound effect plays once at its line. A background
// sound loops from screen to screen until another takes over or the scene changes, fading
// in and out.

const FADE_MS = 800;
/** Background sounds sit under the voices. */
const BACKGROUND = 0.5;

export interface Sound {
  /** Speak a line's clip (`null`: silence), cutting the one before. */
  speak(id: string | null | undefined): void;
  /** Play a sound effect once. */
  effect(id: string): void;
  /** The background sound (`null`: none), crossfading from the one playing. */
  ambience(id: string | null | undefined): void;
  /** Stop the voice and sound effects (moving on). */
  cut(): void;
  /** Stop everything at once. */
  stop(): void;
  /** Stop everything and let go (leaving the play screen). */
  dispose(): void;
  setVolume(v: number): void;
  /** Hold everything where it is, or let it go on. */
  hold(on: boolean): void;
}

export function sound(url: (id: string) => string): Sound {
  let volume = 1;
  let voice: HTMLAudioElement | null = null;
  const effects = new Set<HTMLAudioElement>();
  let bg: { id: string; el: HTMLAudioElement; timer: number } | null = null;

  // One element for the voice, reused: a phone that let it play once keeps letting it.
  const voiceEl = new Audio();
  // Refused by the browser (autoplay rules; phones stop a page's sound after it's been in
  // the background or the screen locked: 2026-11-29 alpha, voices silent until a reload):
  // tried again on the reader's next touch, while it's still the one wanted.
  const blocked = new Set<HTMLAudioElement>();
  // On hold: what was playing, or was asked for since, plays once it's let go.
  let holding = false;
  const held = new Set<HTMLAudioElement>();
  const forget = (a: HTMLAudioElement) => {
    blocked.delete(a);
    held.delete(a);
  };
  const play = (a: HTMLAudioElement) => {
    blocked.delete(a);
    if (holding) return void held.add(a);
    a.play().catch((e: unknown) => {
      if (e instanceof DOMException && e.name === "NotAllowedError") blocked.add(a);
    });
  };
  const retry = () => {
    // A copy: playing takes it out of the set, and a refusal puts it back.
    for (const a of Array.from(blocked)) play(a);
  };
  const TOUCHES = ["pointerdown", "keydown", "touchend"];
  for (const ev of TOUCHES) document.addEventListener(ev, retry, { capture: true });
  // Move an element's volume to `to` over FADE_MS, then call `done`.
  const fade = (a: HTMLAudioElement, to: number, done?: () => void) => {
    const from = a.volume;
    const t0 = performance.now();
    const t = window.setInterval(() => {
      const k = Math.min(1, (performance.now() - t0) / FADE_MS);
      a.volume = Math.max(0, Math.min(1, from + (to - from) * k));
      if (k >= 1) {
        clearInterval(t);
        done?.();
      }
    }, 40);
    return t;
  };

  const stopVoice = () => {
    voice?.pause();
    if (voice) forget(voice);
    voice = null;
  };
  const stopEffects = () => {
    for (const a of effects) {
      a.pause();
      forget(a);
    }
    effects.clear();
  };

  return {
    speak(id) {
      stopVoice();
      if (!id) return;
      const a = voiceEl;
      a.src = url(id);
      a.volume = volume;
      voice = a;
      play(a);
    },
    effect(id) {
      const a = new Audio(url(id));
      a.volume = volume;
      effects.add(a);
      a.addEventListener("ended", () => effects.delete(a));
      play(a);
    },
    ambience(id) {
      if ((bg?.id ?? null) === (id ?? null)) return;
      if (bg) {
        const old = bg;
        clearInterval(old.timer);
        forget(old.el);
        fade(old.el, 0, () => old.el.pause());
        bg = null;
      }
      if (!id) return;
      const el = new Audio(url(id));
      el.loop = true;
      el.volume = 0;
      play(el);
      bg = { id, el, timer: fade(el, volume * BACKGROUND) };
    },
    cut() {
      stopVoice();
      stopEffects();
    },
    stop() {
      stopVoice();
      stopEffects();
      if (bg) {
        clearInterval(bg.timer);
        bg.el.pause();
        forget(bg.el);
        bg = null;
      }
    },
    dispose() {
      this.stop();
      for (const ev of TOUCHES) document.removeEventListener(ev, retry, { capture: true });
    },
    hold(on) {
      if (on === holding) return;
      holding = on;
      if (on) {
        for (const a of [voice, bg?.el, ...effects])
          if (a && !a.paused && !a.ended) {
            a.pause();
            held.add(a);
          }
        return;
      }
      const again = [...held];
      held.clear();
      for (const a of again) play(a);
    },
    setVolume(v) {
      volume = Math.max(0, Math.min(1, v));
      if (voice) voice.volume = volume;
      for (const a of effects) a.volume = volume;
      if (bg) {
        clearInterval(bg.timer);
        bg.el.volume = volume * BACKGROUND;
      }
    },
  };
}
