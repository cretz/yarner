// Where a story comes from. The server (`StoryApi`) supports everything; a read-only
// source (a static player reading an exported bundle) implements `Source` alone and sets
// `edit` to null, which hides every editing feature.

import type {
  Anchor,
  AdvanceResult,
  ExportReport,
  FilmView,
  Hop,
  MediaAbout,
  MapView,
  ObjectInput,
  Play,
  PlayView,
  Problem,
  QueueEntry,
  RadioView,
  Reaction,
  Save,
  Scope,
  ServerMsg,
  Settings,
  SetupView,
  StoryInfo,
  StoryRef,
  Voice,
  Writing,
} from "./api.ts";

export interface Source {
  readonly kind: "server" | "bundle";
  /** Editing features; null when the source is read-only. */
  readonly edit: Editor | null;

  info(): Promise<StoryInfo>;
  lock(): Promise<void>;
  mediaUrl(id: string): string;
  /** Live events; returns an unsubscribe function. */
  subscribe(play: string | null, on: (m: ServerMsg) => void): () => void;

  plays(): Promise<Play[]>;
  newPlay(name?: string): Promise<{ id: string }>;
  play(p: string): Promise<PlayView>;
  deletePlay(p: string): Promise<void>;
  advance(p: string, exit?: number | null): Promise<{ result: AdvanceResult; view: PlayView }>;
  back(p: string): Promise<PlayView>;
  rewind(p: string, index: number): Promise<PlayView>;
  /** Part of the path was deleted: back to the closest screen still there. */
  toRemaining(p: string): Promise<PlayView>;
  favor(p: string, exit: number | null): Promise<void>;
  /** The story ended here: write on from it (needs a generator). */
  keepGoing?(p: string): Promise<{ result: AdvanceResult; view: PlayView }>;
  /** At a decision, the player's own choice (needs a generator). */
  ownChoice?(p: string, text: string): Promise<{ result: AdvanceResult; view: PlayView }>;
  /** Save a playthrough's place, in `slot` of the save screen (replacing what's there). */
  save(p: string, name: string, slot?: number, line?: number): Promise<{ id: string }>;
  saves(): Promise<Save[]>;
  load(save: string, play: string): Promise<PlayView>;
  deleteSave(save: string): Promise<void>;
  map(play?: string | null): Promise<MapView>;
  /** A movie's film along the playthrough. */
  film(play?: string | null): Promise<FilmView>;
  /** The film joined into one mp4 to save (only where it can be built). */
  filmUrl?(play?: string | null): string;
  prefs(): Promise<unknown>;
  setPrefs(prefs: unknown): Promise<void>;
}

export interface Editor {
  /** What's being made and lined up. */
  queue(): Promise<{ jobs: QueueEntry[]; idle: boolean; writing?: Writing | null }>;
  /** What failed and isn't dealt with yet. */
  problems(): Promise<Problem[]>;
  /** Try everything that failed again, with the settings as they are now. */
  retryFailed(): Promise<void>;
  /** Go on without what failed. */
  goWithoutFailed(): Promise<void>;
  /** Delete the story for good (the passphrase again confirms it). */
  deleteStory(passphrase: string): Promise<void>;
  /** A new, empty story with this one's setup (this one is left as it is). */
  newFromSetup(title: string, passphrase: string): Promise<StoryRef>;
  /** Generate in the background for `hours`, or (a movie, `untilDone`) until it's done. */
  keep(hours: number, untilDone?: boolean): Promise<void>;
  /** Mark it finished (nothing new is written), or carry on writing it. */
  setFinished(on: boolean): Promise<void>;
  /** A radio station, for a listener: what's playing, what's made, the library. */
  radio(p: string): Promise<RadioView>;
  /** On to the next song; the one playing needs a reaction (here or with `react`). */
  radioNext(p: string, reaction?: Reaction): Promise<{ result: AdvanceResult; view: RadioView }>;
  /** Play a song from the library now. */
  radioPlay(p: string, song: string): Promise<RadioView>;
  /** Ask for a song (and a recording it takes its sound after). */
  requestSong(text: string, reference?: string | null): Promise<{ id: string }>;
  react(song: string, reaction: Reaction): Promise<void>;
  deleteSongs(ids: string[]): Promise<{ deleted: number }>;
  setTitle(title: string): Promise<void>;
  setup(play?: string | null): Promise<SetupView>;
  /** The whole plan of the movie this reader is in, their clip marked (null: none yet). */
  plan(p: string): Promise<{ plan: string | null }>;
  setPrompt(id: string, text: string, anchor: Anchor, scope?: Scope): Promise<{ rev: string }>;
  everywhere(rev: string): Promise<{ rev: string }>;
  putObject(o: ObjectInput): Promise<{ id: string }>;
  /** Save an object's voice and make clips of the deliveries in `make` (by index). */
  makeVoice(id: string, voice: Voice, make: number[], anchor?: Anchor): Promise<Voice>;
  removeObject(id: string, anchor: Anchor): Promise<void>;
  /** How a picture or video was made (its prompt as sent) and its earlier takes. */
  mediaAbout(id: string): Promise<MediaAbout>;
  /** Make it again in place: `prompt` sent word for word, or put together afresh. */
  retryMedia(id: string, prompt?: string): Promise<void>;
  /** Put an earlier take back (its index among the earlier ones). */
  putBackMedia(id: string, take: number): Promise<void>;
  /** Delete what came after the beat on screen, or (`withThis`) it too. */
  deleteFrom(p: string, withThis: boolean): Promise<PlayView>;
  setSettings(settings: Settings, anchor: Anchor): Promise<void>;
  upload(file: Blob, caption: string, objects: string[]): Promise<{ id: string }>;
  generate(prompt: string, caption: string, objects: string[]): Promise<{ id: string }>;
  jump(p: string, beat: string, via?: Hop[]): Promise<PlayView>;
  /** Write the beat on screen again (with a note for it); what's after it stays. */
  rerun(p: string, prompt?: string, scope?: Scope): Promise<PlayView>;
  fork(p: string, prompt?: string): Promise<PlayView>;
  version(p: string, beat: string): Promise<PlayView>;
  export(passphrase: string): Promise<{ blob: Blob; report: ExportReport | null }>;
}
