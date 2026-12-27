// Typed wrappers for the yarner server's HTTP API. Shapes mirror the Rust view types
// (yarner-engine view.rs, model.rs, plays.rs, engine.rs).

import type { Editor, Source } from "./source.ts";
import { connect } from "./ws.ts";
import { signal } from "./ui.ts";

export type Anchor = string | null;
/** Where a prompt applies: the beat itself, it and everything after, or just the next. */
export type Scope = "here" | "from_here" | "next";

export interface Line {
  speaker?: string | null;
  text: string;
  /** How it's said: one of the speaker's deliveries, by name. */
  tone?: string | null;
}

/** One way a voice speaks, and its clip (audio media). */
export interface Delivery {
  name: string;
  how: string;
  clip?: string | null;
  /** What the clip says. */
  words: string;
}

/** A talking object's voice: how it sounds, and a clip per delivery. */
export interface Voice {
  description: string;
  /** What every made clip says. */
  words: string;
  deliveries: Delivery[];
}

/** A sound a beat plays: once at its line, or a background loop from it. */
export interface SoundCue {
  media: string;
  line: number;
  looped?: boolean;
}

export type MediaKind = "image" | "video" | "audio";
export type MediaStatus = "requested" | "ready" | "failed";

export interface MediaView {
  id: string;
  kind: MediaKind;
  status: MediaStatus;
  mime: string | null;
  caption: string;
  width: number;
  height: number;
  /** The take on screen (tried again / put back): changes when the picture does. */
  take?: number;
  /** How long it took to make (seconds; none for what was made before this was kept). */
  took_secs?: number;
}

/** How long a screen's parts took to make (seconds). */
export interface Took {
  writing?: number;
  screen?: number;
  voices?: number[];
  sounds?: number[];
}

/** Work under way on a movie's clip. */
export interface Making {
  stage: "writing" | "filming" | "waiting";
  progress?: number;
  secs: number;
}

/** What went to the generator for a picture or video, word for word. */
export interface Sent {
  prompt: string;
  model: string;
  refs: string[];
  loras: string[];
  voices: number;
  at: number;
}

/** Edit mode: how a picture or video was made, and its earlier takes. */
export interface MediaAbout {
  id: string;
  kind: MediaKind;
  status: MediaStatus;
  /** What the storyteller asked for. */
  asked: string;
  /** What was sent for the take on screen (null: made before prompts were kept). */
  sent: Sent | null;
  /** Being made again (the take on screen stays until the new one is made). */
  redoing: boolean;
  /** The author's own prompt it's being made again with. */
  redo_prompt: string | null;
  /** The last try again failed (the take on screen stayed). */
  redo_failed: string | null;
  /** Earlier takes, oldest first: each one's prompt, when kept. */
  earlier: (string | null)[];
  error: string | null;
}

export interface ChoiceView {
  label: string;
  /** One the player wrote themselves. */
  own?: boolean;
  /** The screen behind it is ready: written, and its picture painted. */
  ready: boolean;
  /** Its beat is being written. */
  generating: boolean;
  /** Its beat is written and its picture is being painted. */
  painting?: boolean;
  /** …and that picture is a video. */
  filming?: boolean;
  /** Its picture is made; its voices or sounds are being made. */
  voicing?: boolean;
  /** How far that picture or video is, 0..1, when known. */
  progress?: number;
  /** What's made for it failed and is tried again shortly. */
  retrying?: boolean;
  /** Waiting its turn: where it stands in line (1 = next). */
  line?: number;
  /** Started, but the generator is still loading the model that makes it. */
  loading?: boolean;
}

export type NextView =
  | {
      type: "continue";
      ready: boolean;
      generating: boolean;
      painting?: boolean;
      filming?: boolean;
      voicing?: boolean;
      progress?: number;
      retrying?: boolean;
      line?: number;
      loading?: boolean;
    }
  | { type: "choices"; choices: ChoiceView[] }
  | { type: "end" };

export interface BeatView {
  id: string;
  lines: Line[];
  shows: MediaView | null;
  screen: MediaView | null;
  label: string | null;
  next: NextView;
  pending: boolean;
  stale: boolean;
  seen: boolean;
  epoch: number;
  version: number;
  versions: string[];
  /** Each line's spoken clip (by line; null: not spoken). */
  voices?: (string | null)[];
  /** Sounds it plays. */
  sounds?: SoundCue[];
  /** The background sound playing on this screen. */
  ambience?: string | null;
  /** At this decision the player may write their own choice. */
  own_choices?: boolean;
  /** How long what this screen made took. */
  took?: Took;
}

export interface HistoryEntry {
  index: number;
  beat: string;
  lines: Line[];
  chose: string | null;
}

export interface PlayView {
  id: string;
  name: string;
  beat: BeatView | null;
  depth: number;
  favor: number | null;
  regenerating: boolean;
  waiting_for_start: boolean;
  /** Before the opening shows: what's being made for it and how far (0..1). */
  opening?: [string, number | null];
  state: [string, string][];
  /** The scene the reader is in, as planned: (what, text) rows. */
  scene?: [string, string][];
  /** The story still to come as outlined, for the author (it gives the story away). */
  outline?: string;
  history: HistoryEntry[];
  /** While waiting for the next beat: its lines written so far. */
  draft?: Line[] | null;
  /** The story's picture size: the play screen keeps this shape. */
  frame?: [number, number];
  /** Part of this path was deleted: how many screens from the start are still there. */
  deleted?: number;
  /** The story is marked finished: what isn't written stays unwritten. */
  finished?: boolean;
}

export interface Hop {
  beat: string;
  exit?: number | null;
}

export interface Play {
  id: string;
  name: string;
  path: Hop[];
  at: number;
}

export interface Save {
  id: string;
  name: string;
  play: string;
  path: Hop[];
  thumb: string | null;
  excerpt: string;
  /** The line of the beat on screen when saved. */
  line?: number | null;
  /** Saved at a decision: the choices that were on screen. */
  choices?: string[];
  /** Its place on the save screen. */
  slot?: number | null;
  at: number;
}

export interface MapNode {
  id: string;
  label: string | null;
  excerpt: string;
  thumb: string | null;
  /** The thumb is a video. */
  video?: boolean;
  pending: boolean;
  seen: boolean;
  on_path: boolean;
  ending: boolean;
  path_index: number | null;
  /** Its picture, video or voices being made right now. */
  making?: ("image" | "video" | "audio")[];
}

export interface MapEdge {
  from: string;
  exit: number;
  to: string;
  label: string | null;
  rejoin: boolean;
}

export interface MapView {
  root: string | null;
  /** Every version of the opening (the root first). */
  openings?: string[];
  nodes: MapNode[];
  edges: MapEdge[];
  generating: [string, number][];
  /** Of those, the ones being written right now (the rest are lined up). */
  writing?: [string, number][];
  /** Options not written yet (a beat and its exit): shown, so a fork shows. */
  unwritten?: [string, number][];
}

export interface PromptRev {
  id: string;
  rev: string;
  anchor: Anchor;
  scope: Scope;
  text: string;
  at: number;
}

export interface PromptView {
  id: string;
  rev: string;
  text: string;
  anchor: Anchor;
  scope: Scope;
  history: PromptRev[];
}

export interface RefImage {
  media: string;
  caption: string;
  /** What pictures drawn from it take from it ("face only"); empty: the model's call. */
  use_for?: string;
}

export interface ObjectRev {
  id: string;
  rev: string;
  anchor: Anchor;
  name: string;
  description: string;
  refs: RefImage[];
  talks?: boolean;
  voice?: Voice | null;
  removed: boolean;
  at: number;
}

export interface ObjectView {
  id: string;
  rev: string;
  name: string;
  description: string;
  refs: [RefImage, MediaView | null][];
  talks: boolean;
  voice: Voice | null;
  /** The voice's clips as they stand, by delivery. */
  clips: (MediaView | null)[];
  anchor: Anchor;
  history: ObjectRev[];
}

/** What a project is, picked when it's made and never changed. */
export type Kind = "story" | "movie" | "radio" | "chat";

/** Settings both kinds have (models, size). */
export interface CommonSettings {
  text_model: string;
  image_model: string;
  image_edit_model: string;
  /** Video with references (a movie's every clip). */
  video_ref_model: string;
  width: number;
  height: number;
  /** How it's framed (pictures' shape; how it's shown on a phone). */
  orientation?: "landscape" | "portrait";
  /** LoRA adapters switched on, by picture/video model id (only these are used). */
  loras?: Record<string, Lora[]>;
  /** Videos' own size; unset = the pictures' size. */
  video_size?: [number, number];
  voice_model?: string;
  voice_design_model?: string;
}

/** A story's own settings. */
export interface StorySettings {
  video_model: string;
  video: boolean;
  think: boolean;
  /** Beats that must pass after a new picture before the next (0 = no limit). */
  picture_gap: number;
  /** Most beats one picture stays up before it must change (0 = no limit). */
  picture_max?: number;
  /** Most beats in a row without a choice before one must be offered (0 = no limit). */
  choice_max?: number;
  /** The story can't end before this many beats (0 = any time). */
  min_beats?: number;
  /** Generating in the background: which unwritten screens go first. */
  fill_order?: "deep" | "balanced" | "wide";
  /** Speak talking characters' lines aloud. */
  voices?: boolean;
  /** Sound effects and background sounds. */
  sounds?: boolean;
  /** The talking object whose voice reads the narration (unset: silent). */
  narrator?: string | null;
  sound_model?: string;
}

/** A movie's own settings. */
export interface MovieSettings {
  /** The longest clip (seconds). */
  clip_secs?: number;
  /** The longest unbroken take, in clips (1: every clip cuts). */
  take_clips?: number;
  /** Most shots in one clip (cuts inside it; 1: one unbroken shot each). */
  clip_shots?: number;
  /** The whole movie is one unbroken shot: every clip after the first carries on. */
  one_take?: boolean;
  /** The script is read again by its writer as a hard editor before the clips are planned. */
  plan_think?: boolean;
  plan_paced?: boolean;
  /** The shortest and longest length (minutes): it ends between them. */
  min_minutes?: number;
  max_minutes?: number;
}

/** A radio station's own settings. */
export interface RadioSettings {
  music_model?: string;
  /** The longest a song runs (seconds). */
  song_secs?: number;
  /** An uploaded recording every song takes its sound after. */
  station_reference?: string | null;
  /** Songs from the library come round again. */
  replay?: boolean;
  /** One song in this many is from the library. */
  replay_every?: number;
  /** Not again within this many songs. */
  no_repeat?: number;
  /** New songs kept made ahead. */
  songs_ahead?: number;
}

/** A chat scenario's own settings. */
export interface ChatSettings {
  chat_style?: "texting" | "in_person";
  /** A live picture of them above the messages. */
  photo_chat?: boolean;
  chat_voices?: boolean;
  /** They know the time, and how long the reader was away. */
  real_time?: boolean;
  they_start?: boolean;
  chat_video_secs?: number;
  /** How often they send pictures, and videos, without being asked. */
  chat_pictures?: HowOften;
  chat_videos?: HowOften;
}

export type HowOften = "asked" | "rarely" | "sometimes" | "often";

/** Settings as saved (flat): only the project's own kind's are shown or used. */
export type Settings = CommonSettings &
  StorySettings &
  MovieSettings &
  RadioSettings &
  ChatSettings;

export type ChatWant = "image" | "video";

/** What the reader said and did. */
export interface ChatSent {
  text?: string;
  action?: string;
}

/** One message of a reply. */
export interface ChatSay {
  /** Who from (null: something happening around them). */
  who: string | null;
  text: string;
  /** A picture or video being thought up. */
  coming?: ChatWant;
  media?: MediaView;
  gone?: boolean;
  error?: string;
  voice?: MediaView;
}

export interface ChatTurn {
  id: string;
  at: number;
  sent?: ChatSent;
  event?: string;
  says: ChatSay[];
  cut?: boolean;
  /** It and the turns beside it (other answers, other words), when there are any. */
  beside?: string[];
}

export interface ChatPerson {
  id: string;
  name: string;
  face?: string;
  here: boolean;
}

/** Something being made for a chat, and how far it is (0..1). */
export interface ChatMaking {
  media: string;
  running: boolean;
  /** Its model is still loading. */
  loading?: boolean;
  progress?: number | null;
}

export interface ChatView {
  id: string;
  name: string;
  style: "texting" | "in_person";
  voices: boolean;
  you: string;
  people: ChatPerson[];
  /** Those of the scenario who aren't in this chat. */
  others: ChatPerson[];
  turns: ChatTurn[];
  total: number;
  /** What's being written. */
  owed: "reply" | "look" | null;
  remembering: boolean;
  /** What's on its way is being put in words now. */
  describing?: boolean;
  /** As much of the reply as has come. */
  draft: ChatSay[];
  suggest: ChatSent[];
  live_on: boolean;
  /** The one picture or video on show: the last one made. */
  current: MediaView | null;
  /** The next live picture, being made (or failed). */
  next: MediaView | null;
  /** What the reader is waiting on (not in the background). */
  front: string[];
  making: ChatMaking[];
  notes: { id: string; who: string; text: string }[];
  can_undo: boolean;
  can_redo: boolean;
}

export interface ChatEntry {
  id: string;
  name: string;
  at: number;
  last: string;
  turns: number;
}

export interface AlbumEntry {
  media: MediaView;
  kind: "live" | "picture" | "video";
  at: number;
  turn: string;
  who: string | null;
  /** Its place is in the chat as it stands. */
  on: boolean;
}

/** Everything done in a chat besides sending and undoing. */
export type ChatDo =
  | { what: "stop" | "go_on" | "retry" | "redo" | "background" | "update" }
  | { what: "look"; video?: boolean }
  | { what: "go_to"; turn: string }
  | { what: "live"; on: boolean }
  | { what: "note"; who: string; text: string }
  | { what: "unnote"; note: string }
  | { what: "person"; who: string; comes: boolean }
  | { what: "rename"; name: string };

export type Reaction = "liked" | "disliked" | "no_opinion";

/** A song, as the player and the library show it. */
export interface SongView {
  id: string;
  title: string;
  description: string;
  lyrics: string;
  seconds: number;
  /** Its audio (a media id). */
  media: string;
  ready: boolean;
  failed?: boolean;
  liked?: boolean | null;
  reacted?: boolean;
  requested?: boolean;
  /** Times this listener heard it. */
  plays: number;
  at: number;
}

/** A listener's station. */
export interface RadioView {
  now: SongView | null;
  waiting: boolean;
  /** What's under way, in words. */
  making: string[];
  /** Requests not made into a song yet. */
  requests: number;
  /** Every song, newest first. */
  library: SongView[];
  finished?: boolean;
  /** New songs stopped: the last few failed (the music model's error). A request tries again. */
  failing?: string;
}

/** A LoRA adapter to blend in: a vault entry, at a weight. */
export interface Lora {
  id: string;
  weight: number;
}

/** An adapter the vault holds for a model (its name, and the weight it was added with). */
export interface Adapter {
  id: string;
  name: string;
  weight?: number;
}

/** A generator model and what it can do (from the server's `GET /api/models`). */
export interface ModelCaps {
  id: string;
  kind: "text" | "image" | "video" | "audio" | null;
  title: string;
  default: boolean;
  downloaded: boolean;
  pausable: boolean;
  max_refs: number;
  /** Reference pictures it can't do without. */
  min_refs?: number;
  ref_tag: string | null;
  size_multiple: number;
  default_size: [number, number] | null;
  max_ref_audios?: number;
  makes_audio?: boolean;
  /** An audio model: speech or a sound, takes a description, speaks in a clip's voice. */
  audio?: { speech: boolean; instruct: boolean; clone: boolean; max_seconds: number } | null;
}

/** Delete every story on this server (no passphrase: asked "are you sure?" first). */
/** The generator's adapter vault (LoRAs) for every story: memory only on the server. */
export const vaultState = () => request<{ set: boolean }>("GET", "/api/vault");
export const setVault = (password: string | null) =>
  request<{ set: boolean; refused?: boolean }>("POST", "/api/vault", {
    password,
  });
/** The adapters the vault holds for a model; `null`: the vault isn't open. */
export const vaultAdapters = (model: string) =>
  request<{ adapters: Adapter[] | null }>(
    "GET",
    `/api/vault/adapters?model=${encodeURIComponent(model)}`,
  );

export const clearAll = () =>
  request<{ deleted: number }>("POST", "/api/clear-all", { confirm: true });

/** "Pause": the GPU given back to you (the alpha's thinfer stopped) or in use. */
export type GpuState = "running" | "pausing" | "paused" | "resuming";
export const gpuState = () => request<{ state: GpuState }>("GET", "/api/gpu").then((r) => r.state);
/** Resolves once it's done: the GPU free, or the background work going again. */
export const setGpuPaused = (paused: boolean) =>
  request<{ state: GpuState }>("POST", "/api/gpu", { paused }).then((r) => r.state);

export const listModels = () =>
  request<{ models: ModelCaps[] }>("GET", "/api/models").then((r) => r.models);

/** One clip of a movie. */
export interface FilmClip {
  beat: string;
  media: string | null;
  seconds: number;
  /** Where it starts in the film (seconds). */
  start: number;
  join: "cut" | "continue";
  /** It opens a scene: the scene's title. */
  label: string | null;
  what: string;
  status: "requested" | "ready" | "failed";
  tries: number;
  redoing: boolean;
  took?: Took;
  /** Being written again or filmed right now. */
  making?: Making;
}

/** A movie as it stands. */
export interface FilmView {
  clips: FilmClip[];
  planned_secs: number;
  /** The least the author wants it to run, when it's planned shorter. */
  short_of?: number;
  /** Seconds from the start that play straight through. */
  made_secs: number;
  ended: boolean;
  /** Who and what in the setup still needs a reference picture (nothing is made till then). */
  unpictured?: string[];
  /** The clip after the last one written, while it's being written. */
  next?: Making;
}

export interface SetupView {
  kind: Kind;
  prompts: PromptView[];
  objects: ObjectView[];
  settings: Settings;
  library: MediaView[];
  /** The pictures-and-video guidance used until the author writes their own. */
  media_guide_default: string;
  /** What a new voice starts with (deliveries and the words its clips say). */
  voice_default: Voice;
}

export interface ExportReport {
  beats: number;
  pending_dropped: number;
  untaken: [string, string][];
  media_unfinished: number;
}

export type AdvanceResult = { type: "moved" } | { type: "waiting" } | { type: "ended" };

export interface StoryRef {
  handle: string;
  id: string;
  title: string;
  kind?: Kind;
}

export interface StoryInfo {
  id: string;
  title: string;
  plays: Play[];
  saves: Save[];
  prefs: unknown;
  keep_secs: number | null;
  /** A movie being made in the background until it's done. */
  keep_until_done?: boolean;
  started: boolean;
  /** A story or a movie. */
  kind: Kind;
  /** Marked finished: nothing new is written. */
  finished?: boolean;
}

export interface QueueEntry {
  id: string;
  kind: "text" | "image" | "video" | "audio" | null;
  priority: number;
  running: boolean;
  progress: number | null;
  /** What it's for, from where the reader is ("Painting the next screen"). */
  label?: string;
  /** Seconds since it was sent. */
  secs?: number;
  /** Not sent yet: waiting for a free slot. */
  lined?: boolean;
}

/** Something that failed, and stays up until it's dealt with. */
export interface Problem {
  what: "picture" | "video" | "voice" | "sound" | "song" | "writing";
  media?: string;
  beat?: string;
  caption?: string;
  why: string;
  /** Given up on (nothing more is made till you say); else it's tried again by itself. */
  stopped: boolean;
}

/** Messages on the story websocket. */
export type ServerMsg =
  | { type: "beat"; beat: string }
  | { type: "media"; media: string }
  | { type: "play"; play: string }
  | { type: "setup" }
  | { type: "chat"; chat: string }
  | { type: "chat_draft"; chat: string; says: ChatSay[] }
  | { type: "draft"; from: string; exit: number }
  | { type: "error"; message: string }
  | { type: "resync" }
  | {
      type: "queue";
      jobs: QueueEntry[];
      idle: boolean;
      writing?: Writing | null;
    };

/** How writing has gone lately (medians over recent beats). */
export interface Writing {
  samples: number;
  wall_secs: number;
  first_line_secs: number;
  prefill_secs: number;
  /** Share continued from the backend's cache. */
  resumed: number;
}

export interface ObjectInput {
  id?: string | null;
  name: string;
  description: string;
  refs: RefImage[];
  talks?: boolean;
  voice?: Voice | null;
  anchor: Anchor;
}

export class ApiError extends Error {
  status: number;
  constructor(status: number, message: string) {
    super(message);
    this.status = status;
  }
}

let lockedHandler: (handle: string | null) => void = () => {};
/** Called when the server says a story is locked (401), with that story's handle. */
export function onLocked(f: (handle: string | null) => void) {
  lockedHandler = f;
}

/** The story handle a request's URL is for ("/api/s/<handle>/..."), if any. */
function handleOf(url: string): string | null {
  const m = /\/api\/s\/([^/?#]+)/.exec(url);
  return m ? decodeURIComponent(m[1]) : null;
}

async function request<T>(
  method: string,
  url: string,
  body?: unknown,
  init: RequestInit = {},
): Promise<T> {
  const headers = new Headers(init.headers);
  let payload = init.body;
  if (body !== undefined) {
    headers.set("content-type", "application/json");
    payload = JSON.stringify(body);
  }
  const res = await fetch(url, {
    ...init,
    method,
    headers,
    body: payload,
    cache: "no-store",
  });
  if (!res.ok) {
    let msg = `${res.status} ${res.statusText}`;
    try {
      msg = ((await res.json()) as { error?: string }).error ?? msg;
    } catch {
      // Not JSON: keep the status line.
    }
    if (res.status === 401) lockedHandler(handleOf(url));
    throw new ApiError(res.status, msg);
  }
  return (await res.json()) as T;
}

// Before a story is open.

/** Whether the server has a generator connected (without one, stories play as far as
 * they're written). Read once at startup. */
export const generatorOn = signal(true);
export const checkServer = () =>
  request<{ ok: boolean; generator?: boolean }>("GET", "/api/ping")
    .then((r) => generatorOn.set(r.generator !== false))
    .catch(() => {});

export const unlock = (passphrase: string) =>
  request<{ stories: StoryRef[] }>("POST", "/api/unlock", { passphrase }).then((r) => r.stories);

export const createStory = (title: string, passphrase: string, kind: Kind) =>
  request<StoryRef>("POST", "/api/stories", { title, passphrase, kind });

export const importBundle = (file: Blob, bundlePassphrase: string, passphrase: string) =>
  request<StoryRef>("POST", "/api/import", undefined, {
    body: file,
    headers: {
      "content-type": "application/octet-stream",
      "x-bundle-passphrase": bundlePassphrase,
      "x-passphrase": passphrase,
    },
  });

/** A media address for one take of it, so a new take isn't mistaken for the old one. An
 * exported story's blob addresses can't take a query (and never get a new take). */
export const takeUrl = (url: string, take: number) =>
  url.startsWith("blob:") ? url : `${url}?take=${take}`;

const q = (params: Record<string, string | null | undefined>) => {
  const s = new URLSearchParams();
  for (const [k, v] of Object.entries(params)) if (v != null) s.set(k, v);
  const t = s.toString();
  return t ? `?${t}` : "";
};

/** One open story on the server. Supports everything, including editing. */
export class StoryApi implements Source, Editor {
  readonly kind = "server";
  readonly edit: Editor = this;
  readonly handle: string;
  readonly base: string;

  constructor(handle: string) {
    this.handle = handle;
    this.base = `/api/s/${handle}`;
  }

  private call<T>(method: string, path: string, body?: unknown, init?: RequestInit) {
    return request<T>(method, this.base + path, body, init);
  }
  private p(play: string) {
    return `/plays/${encodeURIComponent(play)}`;
  }

  info = () => this.call<StoryInfo>("GET", "");
  lock = () => this.call<object>("POST", "/lock", {}).then(() => {});
  deleteStory = (passphrase: string) =>
    this.call<object>("POST", "/delete", { passphrase }).then(() => {});
  newFromSetup = (title: string, passphrase: string) =>
    this.call<StoryRef>("POST", "/new-from-setup", { title, passphrase });
  keep = (hours: number, untilDone = false) =>
    this.call<object>("POST", "/keep", { hours, until_done: untilDone }).then(() => {});
  setFinished = (on: boolean) => this.call<object>("POST", "/finished", { on }).then(() => {});
  radio = (p: string) => this.call<RadioView>("GET", `/radio/${encodeURIComponent(p)}`);
  radioNext = (p: string, reaction?: Reaction) =>
    this.call<{ result: AdvanceResult; view: RadioView }>(
      "POST",
      `/radio/${encodeURIComponent(p)}/next`,
      { reaction: reaction ?? null },
    );
  radioPlay = (p: string, song: string) =>
    this.call<RadioView>("POST", `/radio/${encodeURIComponent(p)}/play`, { song });
  requestSong = (text: string, reference?: string | null) =>
    this.call<{ id: string }>("POST", "/radio/request", { text, reference: reference ?? null });
  react = (song: string, reaction: Reaction) =>
    this.call<object>("POST", "/radio/react", { song, reaction }).then(() => {});
  deleteSongs = (ids: string[]) => this.call<{ deleted: number }>("POST", "/radio/delete", { ids });

  // Chats.
  private c(chat: string) {
    return `/chats/${encodeURIComponent(chat)}`;
  }
  chats = () => this.call<ChatEntry[]>("GET", "/chats");
  newChat = (name: string) => this.call<{ id: string }>("POST", "/chats", { name });
  chat = (c: string, turns: number) =>
    this.call<ChatView>("GET", `${this.c(c)}${q({ turns: String(turns) })}`);
  chatMaking = (c: string) => this.call<ChatMaking[]>("GET", `${this.c(c)}/making`);
  /** `want`: a picture or video comes with the answer. `instead`: in place of a message
   *  sent before (kept beside it). */
  chatSend = (
    c: string,
    x: ChatSent & { when: string; want: ChatWant | null; instead: string | null },
  ) => this.call<object>("POST", `${this.c(c)}/send`, x).then(() => {});
  /** Someone is typing in this chat, until what's returned is called (or the page goes). */
  chatTyping = (c: string) =>
    connect(
      `${location.protocol === "https:" ? "wss:" : "ws:"}//${location.host}${this.base}${this.c(c)}/typing`,
      () => {},
    );
  chatDo = (c: string, x: ChatDo) => this.call<object>("POST", `${this.c(c)}/do`, x).then(() => {});
  chatUndo = (c: string) => this.call<{ sent: ChatSent | null }>("POST", `${this.c(c)}/undo`, {});
  deleteChat = (c: string) => this.call<object>("DELETE", this.c(c)).then(() => {});
  chatAlbum = (c: string) => this.call<AlbumEntry[]>("GET", `${this.c(c)}/album`);
  chatDeleteMedia = (c: string, ids: string[]) =>
    this.call<object>("POST", `${this.c(c)}/album/delete`, { ids }).then(() => {});
  chatSearch = (c: string, words: string) =>
    this.call<{ turn: string; who: string; text: string; at: number }[]>(
      "POST",
      `${this.c(c)}/search`,
      { words },
    );

  setTitle = (title: string) => this.call<object>("POST", "/title", { title }).then(() => {});
  changePassphrase = (passphrase: string) =>
    this.call<object>("POST", "/passphrase", { passphrase }).then(() => {});

  // Setup.
  setup = (play?: string | null) => this.call<SetupView>("GET", `/setup${q({ play })}`);
  setPrompt = (id: string, text: string, anchor: Anchor, scope: Scope = "from_here") =>
    this.call<{ rev: string }>("POST", "/prompt", { id, text, anchor, scope });
  everywhere = (rev: string) => this.call<{ rev: string }>("POST", "/prompt/everywhere", { rev });
  putObject = (o: ObjectInput) => this.call<{ id: string }>("POST", "/object", o);
  /** Save an object's voice and make clips of the deliveries in `make` (by index). */
  makeVoice = (id: string, voice: Voice, make: number[], anchor: Anchor = null) =>
    this.call<{ voice: Voice }>("POST", `/object/${encodeURIComponent(id)}/voice`, {
      voice,
      make,
      anchor,
    }).then((r) => r.voice);

  mediaAbout = (id: string) =>
    this.call<MediaAbout>("GET", `/media/${encodeURIComponent(id)}/about`);
  retryMedia = (id: string, prompt?: string) =>
    this.call<object>("POST", `/media/${encodeURIComponent(id)}/retry`, {
      prompt: prompt ?? null,
    }).then(() => {});
  putBackMedia = (id: string, take: number) =>
    this.call<object>("POST", `/media/${encodeURIComponent(id)}/put-back`, { take }).then(() => {});

  removeObject = (id: string, anchor: Anchor) =>
    this.call<object>("POST", `/object/${encodeURIComponent(id)}/remove`, {
      anchor,
    }).then(() => {});
  setSettings = (settings: Settings, anchor: Anchor) =>
    this.call<object>("POST", "/settings", { settings, anchor }).then(() => {});
  upload = (file: Blob, caption: string, objects: string[]) =>
    this.call<{ id: string }>(
      "POST",
      `/media${q({ caption, objects: objects.join(",") })}`,
      undefined,
      {
        body: file,
        headers: { "content-type": file.type || "application/octet-stream" },
      },
    );
  generate = (prompt: string, caption: string, objects: string[], refs: string[] = []) =>
    this.call<{ id: string }>("POST", "/media/generate", {
      prompt,
      caption,
      objects,
      refs,
    });
  mediaUrl = (id: string) => `${this.base}/media/${encodeURIComponent(id)}`;

  // A movie.
  film = (play?: string | null) => this.call<FilmView>("GET", `/film${q({ play })}`);
  /** The clips made so far joined into one mp4, to save. */
  filmUrl = (play?: string | null) => `${this.base}/film.mp4${q({ play })}`;

  // Playthroughs.
  plays = () => this.call<Play[]>("GET", "/plays");
  newPlay = (name = "") => this.call<{ id: string }>("POST", "/plays", { name });
  play = (p: string) => this.call<PlayView>("GET", this.p(p));
  /** The whole plan of the movie this reader is in, their clip marked (null: none yet). */
  plan = (p: string) => this.call<{ plan: string | null }>("GET", `${this.p(p)}/plan`);
  deletePlay = (p: string) => this.call<object>("DELETE", this.p(p)).then(() => {});
  advance = (p: string, exit?: number | null) =>
    this.call<{ result: AdvanceResult; view: PlayView }>("POST", `${this.p(p)}/advance`, {
      exit: exit ?? null,
    });
  back = (p: string) => this.call<PlayView>("POST", `${this.p(p)}/back`, {});
  rewind = (p: string, index: number) =>
    this.call<PlayView>("POST", `${this.p(p)}/rewind`, { index });
  keepGoing = (p: string) =>
    this.call<{ result: AdvanceResult; view: PlayView }>("POST", `${this.p(p)}/keep-going`, {});
  ownChoice = (p: string, text: string) =>
    this.call<{ result: AdvanceResult; view: PlayView }>("POST", `${this.p(p)}/own-choice`, {
      text,
    });
  favor = (p: string, exit: number | null) =>
    this.call<object>("POST", `${this.p(p)}/favor`, { exit }).then(() => {});
  save = (p: string, name: string, slot?: number, line?: number) =>
    this.call<{ id: string }>("POST", `${this.p(p)}/save`, {
      name,
      slot,
      line,
    });
  saves = () => this.call<Save[]>("GET", "/saves");
  load = (save: string, play: string) =>
    this.call<PlayView>("POST", `/saves/${encodeURIComponent(save)}/load`, {
      play,
    });
  deleteSave = (save: string) =>
    this.call<object>("DELETE", `/saves/${encodeURIComponent(save)}`).then(() => {});
  map = (play?: string | null) => this.call<MapView>("GET", `/map${q({ play })}`);
  prefs = () => this.call<unknown>("GET", "/prefs");
  setPrefs = (prefs: unknown) => this.call<object>("POST", "/prefs", prefs).then(() => {});
  queue = () =>
    this.call<{ jobs: QueueEntry[]; idle: boolean; writing?: Writing | null }>("GET", "/queue");
  problems = () => this.call<{ problems: Problem[] }>("GET", "/problems").then((r) => r.problems);
  retryFailed = () => this.call<object>("POST", "/problems/retry", {}).then(() => {});
  goWithoutFailed = () => this.call<object>("POST", "/problems/without", {}).then(() => {});

  // Edit mode.
  jump = (p: string, beat: string, via?: Hop[]) =>
    this.call<PlayView>("POST", `${this.p(p)}/jump`, {
      beat,
      via: via ?? null,
    });
  deleteFrom = (p: string, withThis: boolean) =>
    this.call<PlayView>("POST", `${this.p(p)}/delete`, { with_this: withThis });
  toRemaining = (p: string) => this.call<PlayView>("POST", `${this.p(p)}/to-remaining`, {});
  rerun = (p: string, prompt?: string, scope: Scope = "here") =>
    this.call<PlayView>("POST", `${this.p(p)}/rerun`, prompt ? { prompt, scope } : {});
  fork = (p: string, prompt?: string) =>
    this.call<PlayView>("POST", `${this.p(p)}/fork`, prompt ? { prompt } : {});
  version = (p: string, beat: string) =>
    this.call<PlayView>("POST", `${this.p(p)}/version`, { beat });

  /** The bundle (zip bytes) and what was left out. */
  async export(passphrase: string): Promise<{ blob: Blob; report: ExportReport | null }> {
    const res = await fetch(`${this.base}/export`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ passphrase }),
      cache: "no-store",
    });
    if (!res.ok) {
      const msg = await res
        .json()
        .then((j: { error?: string }) => j.error)
        .catch(() => null);
      if (res.status === 401) lockedHandler(this.handle);
      throw new ApiError(res.status, msg ?? `${res.status} ${res.statusText}`);
    }
    const blob = await res.blob();
    const report = await this.call<ExportReport>("GET", "/export/report").catch(() => null);
    return { blob, report };
  }

  subscribe(play: string | null, on: (m: ServerMsg) => void): () => void {
    const proto = location.protocol === "https:" ? "wss:" : "ws:";
    return connect(`${proto}//${location.host}${this.base}/ws${q({ play })}`, on);
  }
}
