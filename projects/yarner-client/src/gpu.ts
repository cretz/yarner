// "Pause": the GPU given back (every story stops, the alpha's thinfer is stopped and its
// memory freed; cancelled work is made again on resume). One state for every screen, so
// resuming anywhere (the story list, setup, "Being made" in the menu) shows everywhere.

import { gpuState, setGpuPaused, type GpuState } from "./api.ts";
import { h, signal, toast } from "./ui.ts";

/** null until known, and when there's no server (a file played offline). */
export const gpu = signal<GpuState | null>(null);

export const refreshGpu = () => gpuState().then(gpu.set, () => {});

const toggle = () => {
  const pause = gpu.peek() === "running";
  gpu.set(pause ? "pausing" : "resuming");
  setGpuPaused(pause).then(gpu.set, (e: Error) => {
    toast(e.message, "error");
    void refreshGpu();
  });
};

const label = (s: GpuState) =>
  s === "running"
    ? "⏸ Pause: give the GPU back"
    : s === "paused"
      ? "▶ Resume"
      : s === "pausing"
        ? "Pausing…"
        : "Resuming…";

const button = (s: GpuState) =>
  h(
    "button",
    {
      class: s === "paused" ? "primary" : "",
      name: "gpu-toggle",
      disabled: s === "pausing" || s === "resuming",
      onClick: toggle,
    },
    label(s),
  );

/** The full control ("Being made"): pause or resume, with what it does. */
export function gpuControl(): Node {
  void refreshGpu();
  return h("div", { class: "gpu-control" }, () => {
    const s = gpu();
    if (!s) return null;
    return [
      button(s),
      h(
        "p",
        { class: "muted small" },
        s === "paused"
          ? "Paused: nothing is being made and the GPU is free. Resume to carry on where it left off."
          : s === "resuming"
            ? "Starting the model server again…"
            : s === "pausing"
              ? "Stopping the work and freeing the GPU…"
              : "Pausing stops all background work and frees the GPU for you; what was being made is made again on resume.",
      ),
    ];
  });
}

/** Shown only while paused (or resuming): outside a story, where nothing else says why
 * no model is available and nothing gets made. */
export function pausedBanner(): Node {
  void refreshGpu();
  return h("div", { class: "gpu-control paused-banner" }, () => {
    const s = gpu();
    if (s !== "paused" && s !== "resuming") return null;
    return [
      h(
        "p",
        { class: "notice" },
        s === "paused"
          ? "Paused: the GPU is given back, so no models are available and nothing (pictures, voices, the story) is made. Resume to use them."
          : "Starting the model server again…",
      ),
      button(s),
    ];
  });
}
