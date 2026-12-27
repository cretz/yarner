// A chat: the live picture on top, the messages, and what you say or do next. Replies come
// in as they're written; writing while one does cuts in on it. Pictures and videos are made
// in their place in the chat, each with how far it is, for as many as are asked for.

import type {
  AlbumEntry,
  ChatSay,
  ChatSent,
  ChatTurn,
  ChatView,
  ChatWant,
  MediaView,
  StoryApi,
} from "../api.ts";
import type { Nav } from "../main.ts";
import { liveHeight } from "../look.ts";
import { covered, dropCovers, menuButton, onScreen } from "../menu.ts";
import type { Source } from "../source.ts";
import { startChat } from "./chat-setup.ts";
import { openNewFromSetup } from "./home.ts";
import {
  action,
  bind,
  computed,
  effect,
  fmtDate,
  h,
  layer,
  modal,
  onCleanup,
  root,
  signal,
  toast,
  untrack,
  when,
  type Child,
} from "../ui.ts";

const report = (e: unknown) => toast(e instanceof Error ? e.message : String(e), "error");
/** Turns read at first, and more each time further back is asked for. */
const PAGE = 60;
const ALL = 1_000_000;

/** What's done, between asterisks, set apart from what's said. */
function rich(text: string): Child[] {
  const parts = text.split("*");
  // An asterisk still open (or a stray one) is only an asterisk.
  if (parts.length % 2 === 0) parts.push(`*${parts.pop()}`, "");
  return parts.map((p, i) => (p ? (i % 2 && i < parts.length - 1 ? h("em", null, p) : p) : null));
}

/** A name's own color, the same everywhere. */
function hue(name: string): string {
  let n = 0;
  for (const c of name) n = (n * 31 + c.charCodeAt(0)) % 360;
  return `hsl(${n} 62% 74%)`;
}

/** The reader's date and time, in words. */
const nowWords = () =>
  new Date().toLocaleString("en", {
    weekday: "long",
    day: "numeric",
    month: "long",
    hour: "2-digit",
    minute: "2-digit",
  });

export function chatScreen(src: Source, nav: Nav, chat: string): Node {
  const api = src.edit as StoryApi;
  // What's open over the chat (the album, a picture...): each has the menu's button too, so
  // everything can be covered at once from anywhere, and none outlives this screen.
  const over = new Set<() => void>();
  const closeOver = () => [...over].forEach((c) => c());
  onCleanup(closeOver);
  onScreen({ play: chat, base: closeOver, items: () => chatItems() });
  const opened = (open: (gone: () => void) => () => void) => {
    let close = () => {};
    close = open(() => over.delete(close));
    over.add(close);
  };
  const sheet = (title: string, body: (close: () => void) => Child, cls = "") =>
    opened((gone) =>
      modal(title, body, cls, { lead: menuButton(src, nav, "chat"), onClose: gone }),
    );
  const view = signal<ChatView | null>(null);
  const draft = signal<ChatSay[]>([]);
  /** How far each thing being made is (null: under way, nobody can say how far). */
  const making = signal<
    Record<string, { running: boolean; loading?: boolean; progress?: number | null }>
  >({});
  const text = signal("");
  const act = signal("");
  const doing = signal(false);
  const want = signal<ChatWant | null>(null);
  /** The message of theirs being said differently. */
  const editing = signal<string | null>(null);
  /** The turn tapped: what can be done with it shows. */
  const picked = signal<string | null>(null);
  let turns = PAGE;

  const url = (m: MediaView) => src.mediaUrl(m.id) + (m.take ? `?take=${m.take}` : "");
  const size = (d: ChatSay[]) => d.reduce((n, s) => n + s.text.length + 1, 0);

  // Reading it: one at a time, and again when something changed meanwhile.
  let loading = false;
  let again = false;
  const load = async () => {
    if (loading) return void (again = true);
    loading = true;
    try {
      do {
        again = false;
        const v = await api.chat(chat, turns);
        const before = view.peek();
        const going = v.owed === "reply";
        // What came over the socket meanwhile is newer than what was read.
        const keep = going && before?.total === v.total && size(draft.peek()) > size(v.draft);
        if (!keep) draft.set(going ? v.draft : []);
        making.set(Object.fromEntries(v.making.map((m) => [m.media, m])));
        view.set(v);
      } while (again);
    } catch (e) {
      report(e);
    } finally {
      loading = false;
    }
  };
  void load();
  let soon = 0;
  onCleanup(
    src.subscribe(null, (m) => {
      if (m.type === "chat_draft" && m.chat === chat) {
        if (view.peek()?.owed === "reply") draft.set(m.says);
      } else if ((m.type === "chat" && m.chat === chat) || m.type === "resync") void load();
      else if (m.type === "media") {
        clearTimeout(soon);
        soon = window.setTimeout(load, 60);
      } else if (m.type === "error") toast(m.message, "error");
    }),
  );
  const busy = computed(() => !!view()?.making.length);
  effect(() => {
    if (!busy()) return;
    const t = window.setInterval(() => {
      api.chatMaking(chat).then(
        (l) => making.set(Object.fromEntries(l.map((m) => [m.media, m]))),
        () => {},
      );
    }, 1000);
    return () => clearInterval(t);
  });
  const run = (x: Parameters<StoryApi["chatDo"]>[1]) => api.chatDo(chat, x).then(load);

  // Voices: a new reply is heard message by message, as each is ready.
  const audio = new Audio();
  const heard = new Set<string>();
  let playing: string | null = null;
  let first = true;
  const hush = () => {
    audio.pause();
    playing = null;
    for (const t of view.peek()?.turns ?? [])
      for (const s of t.says) if (s.voice) heard.add(s.voice.id);
  };
  const speak = (id: string, v: MediaView) => {
    playing = id;
    audio.src = url(v);
    audio.play().catch((e: unknown) => {
      if (playing !== id) return;
      playing = null;
      // Refused till the page is touched: said then. Anything else: passed over.
      if (e instanceof DOMException && e.name === "NotAllowedError") return;
      heard.add(id);
      pump();
    });
  };
  const pump = () => {
    if (playing || covered.peek()) return;
    const last = view.peek()?.turns.at(-1);
    if (!last || last.sent) return;
    for (const s of last.says) {
      const v = s.voice;
      if (!v || heard.has(v.id)) continue;
      if (v.status === "ready") return speak(v.id, v);
      if (v.status === "requested") return;
      heard.add(v.id);
    }
  };
  audio.addEventListener("ended", () => {
    if (playing) heard.add(playing);
    playing = null;
    pump();
  });
  document.addEventListener("pointerdown", pump);
  onCleanup(() => {
    document.removeEventListener("pointerdown", pump);
    playing = null;
    audio.pause();
  });
  effect(() => {
    const v = view();
    if (!v) return;
    if (first) hush();
    first = false;
    pump();
  });
  effect(() => {
    if (covered()) {
      audio.pause();
      for (const v of document.querySelectorAll("video")) v.pause();
    } else if (playing) void audio.play().catch(() => {});
    else untrack(pump);
  });

  /** How far something being made is: a ring that fills, or turns when nobody can say. */
  const ring = (id: string) =>
    h(
      "span",
      {
        class: "chat-ring",
        "data-making": id,
        "class:unknown": () => !!making()[id]?.running && making()[id]?.progress == null,
        "style:--p": () => `${Math.round((making()[id]?.progress ?? 0) * 100)}%`,
        title: () => (making()[id]?.running ? "Being made" : "In line"),
      },
      () => {
        const m = making()[id];
        return m?.running ? (m.progress == null ? "" : `${Math.round(m.progress * 100)}`) : "···";
      },
    );

  const face = (who: string) => {
    const p = view()?.people.find((x) => x.name === who);
    return p?.face ? h("img", { class: "face", src: src.mediaUrl(p.face), alt: "" }) : null;
  };

  const picture = (s: ChatSay): Child => {
    if (s.gone) return h("p", { class: "muted small" }, "(deleted)");
    const word = (s.coming ?? s.media?.kind) === "video" ? "video" : "picture";
    if (s.coming)
      return h(
        "div",
        { class: "shot in-line coming" },
        h("span", { class: "muted" }, () =>
          view()?.describing ? `Describing the ${word}…` : `A ${word} is coming`,
        ),
      );
    const m = s.media;
    if (!m) return null;
    if (m.status === "requested")
      return h(
        "div",
        { class: "shot in-line", "data-media": m.id },
        ring(m.id),
        h("span", { class: "muted small" }, () =>
          making()[m.id]?.loading
            ? `Getting ready to make the ${word}…`
            : making()[m.id]?.running
              ? `Making the ${word}`
              : `The ${word} is in line`,
        ),
      );
    if (m.status !== "ready")
      return h(
        "div",
        { class: "shot in-line failed", "data-media": m.id },
        h("span", { class: "small" }, s.error ?? `The ${word} couldn't be made.`),
        action("Try again", () => api.retryMedia(m.id).then(load)),
      );
    // Small here: the last one made is in the main place, and a tap opens any of them.
    return h(
      "div",
      { class: "shot", "data-media": m.id, onClick: (e: Event) => e.stopPropagation() },
      h(
        "button",
        {
          class: "shot-thumb",
          title: "Open it",
          "aria-label": `Open the ${word}`,
          onClick: () => openMedia(m),
        },
        m.kind === "video"
          ? [
              h("video", {
                src: `${url(m)}#t=0.1`,
                preload: "metadata",
                muted: true,
                playsinline: true,
              }),
              h("span", { class: "album-play" }, "▶"),
            ]
          : h("img", { src: url(m), alt: m.caption, loading: "lazy" }),
      ),
      () => (making()[m.id] ? ring(m.id) : null),
    );
  };

  /** One message; `named`: with who it's from over it. */
  const say = (s: ChatSay, named: boolean): Node =>
    h(
      "div",
      { class: s.who ? "msg" : "msg around" },
      named && s.who
        ? h("div", { class: "who", style: `color: ${hue(s.who)}` }, () => face(s.who!), s.who)
        : null,
      s.text
        ? h(
            "p",
            null,
            rich(s.text),
            s.voice?.status === "ready"
              ? h(
                  "button",
                  {
                    class: "link hear",
                    title: "Hear it",
                    onClick: (e: Event) => {
                      e.stopPropagation();
                      hush();
                      speak(s.voice!.id, s.voice!);
                    },
                  },
                  "▸",
                )
              : null,
          )
        : null,
      picture(s),
    );

  const turnNode = (t: ChatTurn, before: string | null, last: boolean): HTMLElement => {
    let who = before;
    const at = t.beside?.indexOf(t.id) ?? -1;
    const to = (d: number) => () => run({ what: "go_to", turn: t.beside![at + d] });
    return h(
      "div",
      {
        class: "turn",
        "class:mine": !!t.sent,
        "data-turn": t.id,
        onClick: () => picked.update((p) => (p === t.id ? null : t.id)),
      },
      t.event ? h("p", { class: "chat-event muted small" }, t.event) : null,
      t.sent
        ? h(
            "div",
            { class: "msg" },
            h(
              "p",
              null,
              t.sent.action ? h("em", null, t.sent.action, t.sent.text ? " " : "") : null,
              rich(t.sent.text ?? ""),
            ),
          )
        : null,
      t.says.map((s) => {
        const named = s.who !== who;
        who = s.who;
        return say(s, named);
      }),
      t.cut ? h("p", { class: "muted small cut" }, "cut off") : null,
      () =>
        picked() === t.id || at >= 0
          ? h(
              "div",
              { class: "turn-tools", onClick: (e: Event) => e.stopPropagation() },
              at >= 0
                ? [
                    action("‹", to(-1), {
                      class: "link",
                      title: "The one before",
                      disabled: () => at === 0,
                    }),
                    h("span", { class: "muted small" }, `${at + 1}/${t.beside!.length}`),
                    action("›", to(1), {
                      class: "link",
                      title: "The next one",
                      disabled: () => at === t.beside!.length - 1,
                    }),
                  ]
                : null,
              picked() === t.id
                ? [
                    t.sent
                      ? h("button", { class: "link", name: "edit", onClick: () => edit(t) }, "Edit")
                      : null,
                    last && t.says.length
                      ? action("Another answer", () => run({ what: "retry" }), {
                          class: "link",
                          name: "retry",
                        })
                      : null,
                    h("span", { class: "muted small" }, fmtDate(t.at)),
                  ]
                : null,
            )
          : null,
    );
  };

  // The messages: each kept as it is on the page until it changes (a video goes on playing
  // while the chat does).
  const log = h("div", { class: "chat-log", role: "log" });
  const list = h("div", { class: "chat-turns" });
  const nodes = new Map<string, { key: string; el: HTMLElement; drop: () => void }>();
  // New words keep the end in view until the reader scrolls up, however little (a reply being
  // written would pull them back down); again once they're back at the end.
  let follow = true;
  let top = 0;
  log.addEventListener(
    "scroll",
    () => {
      const left = log.scrollHeight - log.scrollTop - log.clientHeight;
      const up = log.scrollTop < top;
      top = log.scrollTop;
      // (Something above getting shorter moves it up too, but leaves it at the end.)
      if (left < 4 || (!up && left < 40)) follow = true;
      else if (up) follow = false;
    },
    { passive: true },
  );
  const toEnd = () => {
    if (follow) log.scrollTop = log.scrollHeight;
  };
  const sizes = new ResizeObserver(toEnd);
  sizes.observe(log);
  sizes.observe(list);
  onCleanup(() => {
    sizes.disconnect();
    for (const n of nodes.values()) n.drop();
  });
  effect(() => {
    const v = view();
    if (!v) return;
    untrack(() => {
      const there = new Set(v.turns.map((t) => t.id));
      for (const [id, n] of nodes)
        if (!there.has(id)) {
          n.drop();
          n.el.remove();
          nodes.delete(id);
        }
      let who: string | null = null;
      let at: ChildNode | null = list.firstChild;
      v.turns.forEach((t, i) => {
        const last = i === v.turns.length - 1;
        const key = JSON.stringify([t, who, last]);
        let n = nodes.get(t.id);
        if (n?.key !== key) {
          const old = n;
          const from = who;
          n = root((drop) => ({ key, el: turnNode(t, from, last), drop }));
          if (old) {
            old.drop();
            if (at === old.el) at = n.el;
            old.el.replaceWith(n.el);
          }
          nodes.set(t.id, n);
        }
        if (at === n.el) at = n.el.nextSibling;
        else list.insertBefore(n.el, at);
        who = t.sent || t.event ? null : (t.says.at(-1)?.who ?? null);
      });
      toEnd();
    });
  });

  // (A picture or video under way has to stop first.)
  const pausing = computed(() => Object.values(making()).some((m) => m.running));
  const writing = h("div", { class: "chat-draft", "aria-live": "polite" }, () => {
    const v = view();
    if (v?.owed !== "reply") return null;
    const d = draft();
    pausing();
    return untrack(() => {
      if (!d.length) {
        const here = v.people.filter((p) => p.here);
        return h(
          "p",
          { class: "muted small typing" },
          v.remembering
            ? "Taking in the chat so far…"
            : pausing()
              ? "Pausing what's being made, then they answer…"
              : here.length === 1
                ? v.style === "texting"
                  ? `${here[0].name} is typing…`
                  : `${here[0].name}…`
                : v.style === "texting"
                  ? "Typing…"
                  : "…",
        );
      }
      const t = v.turns.at(-1);
      let who = t && !t.sent && !t.event ? (t.says.at(-1)?.who ?? null) : null;
      return d.map((s) => {
        const named = s.who !== who;
        who = s.who;
        return say(s, named);
      });
    });
  });
  effect(() => {
    draft();
    toEnd();
  });

  /** To a turn's place, wherever it is (back on it, when it was undone or left). */
  const show = async (turn: string) => {
    if (!view.peek()?.turns.some((t) => t.id === turn)) {
      turns = ALL;
      await load();
    }
    if (!view.peek()?.turns.some((t) => t.id === turn)) await run({ what: "go_to", turn });
    const el = nodes.get(turn)?.el;
    if (!el) return;
    follow = false;
    el.scrollIntoView({ block: "center" });
    el.classList.add("found");
    setTimeout(() => el.classList.remove("found"), 1600);
  };

  const again1 = (m: MediaView) => api.retryMedia(m.id).then(load);
  const remove = async (ids: string[], what: string) => {
    if (!confirm(`Delete ${what} for good? Its place in the chat will say so.`)) return false;
    await api.chatDeleteMedia(chat, ids);
    await load();
    return true;
  };

  /** One picture or video, as large as the screen. */
  function openMedia(m: MediaView, entry?: AlbumEntry, done?: () => void) {
    mainVideo()?.pause();
    opened((gone) =>
      layer(
        (close) =>
          h(
            "div",
            { class: "chat-media", role: "dialog", "aria-label": "Picture", onClick: close },
            menuButton(src, nav, "chat"),
            m.kind === "video"
              ? h("video", {
                  src: url(m),
                  controls: true,
                  autoplay: true,
                  playsinline: true,
                  onClick: (e: Event) => e.stopPropagation(),
                })
              : h("img", { src: url(m), alt: m.caption }),
            h(
              "div",
              { class: "row wrap center", onClick: (e: Event) => e.stopPropagation() },
              entry
                ? action(entry.on ? "Show in chat" : "Go back to where it was", async () => {
                    close();
                    done?.();
                    await show(entry.turn);
                  })
                : null,
              action("Make it again", async () => {
                await again1(m);
                close();
              }),
              action(
                "Delete",
                async () => {
                  if (await remove([m.id], "it")) close();
                },
                { class: "danger" },
              ),
              h("button", { onClick: close }, "Close"),
            ),
          ),
        gone,
      ),
    );
  }

  const openAlbum = () =>
    sheet(
      "Album",
      (close) => {
        const all = signal<AlbumEntry[] | null>(null);
        const tab = signal("all");
        const fetchAll = () => api.chatAlbum(chat).then(all.set, report);
        void fetchAll();
        // Whatever is made meanwhile comes in.
        effect(() => {
          view();
          untrack(() => void fetchAll());
        });
        const TABS = [
          ["all", "All"],
          ["live", "Live"],
          ["picture", "Photos"],
          ["video", "Videos"],
        ];
        const shown = () => (all() ?? []).filter((a) => tab() === "all" || a.kind === tab());
        return h(
          "div",
          { class: "album" },
          h(
            "nav",
            { class: "tabs" },
            TABS.map(([k, label]) =>
              h(
                "button",
                { "data-album": k, "class:on": () => tab() === k, onClick: () => tab.set(k) },
                () => {
                  const n = (all() ?? []).filter((a) => k === "all" || a.kind === k).length;
                  return `${label} ${n || ""}`;
                },
              ),
            ),
          ),
          h("div", { class: "album-grid" }, () => {
            const l = shown();
            if (!all()) return null;
            if (!l.length) return h("p", { class: "muted" }, "Nothing here yet.");
            return untrack(() =>
              l.map((a) =>
                a.media.status === "ready"
                  ? h(
                      "button",
                      {
                        class: "album-item",
                        "class:off": !a.on,
                        "data-media": a.media.id,
                        title: [a.who, fmtDate(a.at), a.on ? "" : "not in the chat now"]
                          .filter(Boolean)
                          .join(" · "),
                        onClick: () => openMedia(a.media, a, close),
                      },
                      a.media.kind === "video"
                        ? [
                            h("video", {
                              src: `${url(a.media)}#t=0.1`,
                              preload: "metadata",
                              muted: true,
                              playsinline: true,
                            }),
                            h("span", { class: "album-play" }, "▶"),
                          ]
                        : h("img", { src: url(a.media), alt: a.media.caption, loading: "lazy" }),
                    )
                  : h(
                      "button",
                      {
                        class: "album-item",
                        onClick: () => {
                          close();
                          show(a.turn).catch(report);
                        },
                      },
                      a.media.status === "requested" ? ring(a.media.id) : "failed",
                    ),
              ),
            );
          }),
        );
      },
      "wide",
    );

  const openSearch = () =>
    sheet("Search", (close) => {
      const words = signal("");
      const found = signal<Awaited<ReturnType<StoryApi["chatSearch"]>>>([]);
      let timer = 0;
      effect(() => {
        const w = words();
        clearTimeout(timer);
        timer = window.setTimeout(() => api.chatSearch(chat, w).then(found.set, report), 150);
      });
      return h(
        "div",
        { class: "form" },
        h("input", {
          name: "chat-search",
          autocomplete: "off",
          placeholder: "Words in this chat",
          ...bind(words),
        }),
        h("div", { class: "chat-rows" }, () =>
          found().length
            ? found()
                .slice(0, 200)
                .map((f) =>
                  h(
                    "button",
                    {
                      class: "chat-row",
                      onClick: () => {
                        close();
                        show(f.turn).catch(report);
                      },
                    },
                    h(
                      "span",
                      { class: "chat-row-top" },
                      h("strong", null, f.who),
                      h("span", { class: "muted small" }, fmtDate(f.at)),
                    ),
                    h("span", { class: "small" }, f.text),
                  ),
                )
            : words().trim()
              ? h("p", { class: "muted small" }, "Nothing found.")
              : null,
        ),
      );
    });

  /** Someone made on the spot: in the setup from then on, and in this chat at once. */
  const someoneNew = (done: () => void) => {
    const name = signal("");
    const about = signal("");
    let file: File | null = null;
    return h(
      "div",
      { class: "form someone-new" },
      h("input", { name: "new-name", autocomplete: "off", placeholder: "Name", ...bind(name) }),
      h("textarea", {
        name: "new-about",
        rows: 3,
        placeholder: "Who they are, how they look, how they talk",
        ...bind(about),
      }),
      h(
        "label",
        null,
        "A picture of them (if you have one)",
        h("input", {
          type: "file",
          name: "new-picture",
          accept: "image/*",
          onChange: (e: Event) => (file = (e.target as HTMLInputElement).files?.[0] ?? null),
        }),
      ),
      h(
        "div",
        { class: "row" },
        action(
          "Bring them in",
          async () => {
            const n = name().trim();
            const pic = file ? await api.upload(file, n, []) : null;
            const { id } = await api.putObject({
              name: n,
              description: about().trim(),
              refs: pic ? [{ media: pic.id, caption: n }] : [],
              talks: true,
              anchor: null,
            });
            await run({ what: "person", who: id, comes: true });
            done();
          },
          { class: "primary", name: "bring-in", disabled: () => !name().trim() },
        ),
        h("button", { class: "link", onClick: done }, "Never mind"),
      ),
      h("p", { class: "muted small" }, "A voice and more can be given in Setup."),
    );
  };

  const openPeople = () =>
    sheet("Who's here", () => {
      const who = signal("");
      const note = signal("");
      const adding = signal(false);
      const here = () => (view()?.people ?? []).filter((p) => p.here);
      const person = (id: string, name: string, comes: boolean) =>
        h(
          "div",
          { class: "row", "data-person": name },
          h("span", { class: "who", style: `color: ${hue(name)}` }, () => face(name), name),
          h("span", { class: "grow" }),
          comes || here().length > 1
            ? action(comes ? "Bring in" : "Leaves", () => run({ what: "person", who: id, comes }))
            : null,
        );
      return h(
        "div",
        { class: "form people" },
        () => here().map((p) => person(p.id, p.name, false)),
        () => (view()?.others ?? []).map((p) => person(p.id, p.name, true)),
        when(
          () => !adding(),
          () =>
            h(
              "button",
              { class: "link", name: "someone-new", onClick: () => adding.set(true) },
              "Bring in someone new",
            ),
        ),
        when(adding, () => someoneNew(() => adding.set(false))),
        h("h3", null, "Tell one of them something"),
        h(
          "p",
          { class: "muted small" },
          "Only they know, and they act on it from now on. The others never see it.",
        ),
        h(
          "select",
          {
            name: "note-who",
            onChange: (e: Event) => who.set((e.target as HTMLSelectElement).value),
          },
          () => here().map((p) => h("option", { value: p.id, selected: p.id === who() }, p.name)),
        ),
        h("textarea", {
          name: "note-text",
          autocomplete: "off",
          rows: 2,
          placeholder: "You're hiding something from the others…",
          ...bind(note),
        }),
        action(
          "Tell them",
          async () => {
            await run({ what: "note", who: who() || here()[0].id, text: note() });
            note.set("");
          },
          { class: "primary", disabled: () => !note().trim() },
        ),
        () =>
          (view()?.notes ?? []).map((n) =>
            h(
              "div",
              { class: "row note" },
              h(
                "span",
                { class: "grow small" },
                h("strong", null, view()?.people.find((p) => p.id === n.who)?.name ?? "?"),
                `: ${n.text}`,
              ),
              action("Take back", () => run({ what: "unnote", note: n.id }), { class: "link" }),
            ),
          ),
      );
    });

  // Sent ones not begun yet: they can be let go of.
  const waiting = () =>
    (view()?.turns ?? [])
      .flatMap((t) => t.says.flatMap((x) => (x.media?.status === "requested" ? [x.media.id] : [])))
      .filter((id) => !making()[id]?.running);
  const fullscreen = () =>
    document.fullscreenElement
      ? document.exitFullscreen()
      : document.documentElement.requestFullscreen();

  const openRename = () =>
    sheet("This chat's name", (close) => {
      const name = signal(view.peek()?.name ?? "");
      return h(
        "div",
        { class: "form" },
        h("input", {
          name: "chat-name",
          autocomplete: "off",
          "aria-label": "This chat's name",
          ...bind(name),
        }),
        action(
          "Save",
          async () => {
            await run({ what: "rename", name: name() });
            close();
          },
          { class: "primary", disabled: () => !name().trim() },
        ),
      );
    });

  /** This chat's own things, first in the menu. */
  const chatItems = () => {
    // (Nothing of the chat is in here, not even its name: it's opened to hide it. What it
    // leads to is there before the menu goes: the chat never shows in between.)
    const item = (label: Child, go: () => unknown, props = {}) =>
      action(
        label,
        async () => {
          closeOver();
          await go();
          dropCovers();
        },
        { class: "menu-item", ...props },
      );
    return h(
      "div",
      { class: "menu-group chat-items" },
      item("Album", openAlbum, { name: "album" }),
      item("Search", openSearch, { name: "search" }),
      item("Who's here, private notes", openPeople, { name: "people" }),
      item(
        () => (view()?.live_on ? "Switch the live picture off" : "Switch the live picture on"),
        () => run({ what: "live", on: !view.peek()?.live_on }),
        { name: "live-toggle" },
      ),
      () => {
        const n = waiting().length;
        return n
          ? item(
              `Let go of what's in line (${n})`,
              () => api.chatDeleteMedia(chat, untrack(waiting)).then(load),
              { name: "clear-line", title: "Pictures and videos sent but not begun yet" },
            )
          : null;
      },
      item(
        "Bring it up to the setup as it is now",
        () => run({ what: "update" }).then(() => toast("This chat now goes by the setup.")),
        { title: "Models, settings, the situation, and those here as they are now" },
      ),
      // (An iPhone's browser has no fullscreen for a page.)
      document.fullscreenEnabled
        ? item(document.fullscreenElement ? "Leave fullscreen" : "Fullscreen", fullscreen, {
            name: "fullscreen",
          })
        : null,
      item("Rename this chat", openRename, { name: "rename" }),
      item("New chat", () => startChat(src, nav), {
        name: "new-chat",
        title: "A fresh one with the same people and situation (this one's kept)",
      }),
      item(
        "New chat scenario from this setup",
        async () => openNewFromSetup(src, nav, (await src.info()).title, "chat"),
        { title: "A copy of the whole setup, to change (this one stays)" },
      ),
      item(
        "Delete this chat",
        async () => {
          if (!confirm("Delete this chat for good, with every picture and video in it?")) return;
          await api.deleteChat(chat);
          nav.go({ to: "home" });
        },
        { class: "menu-item danger" },
      ),
    );
  };

  // The main place: the last picture or video made, whatever it came from (older ones are in
  // the album). A video plays once and stays; what's made meanwhile goes up when it's over.
  const up = signal<{ m: MediaView; play: boolean } | null>(null);
  const keyOf = (m: MediaView | null | undefined) => (m ? `${m.id}:${m.take ?? 0}` : "");
  let target = "";
  let since = 0;
  let gone = false;
  onCleanup(() => (gone = true));
  function putUp(m: MediaView | null, play: boolean) {
    const mine = (target = keyOf(m));
    if (!m) return up.set(null);
    if (m.kind === "video") {
      since = Date.now();
      return up.set({ m, play });
    }
    // Once it's all there.
    const img = new Image();
    img.src = url(m);
    void img
      .decode()
      .catch(() => {})
      .then(() => !gone && mine === target && up.set({ m, play }));
  }
  const mainVideo = () => document.querySelector<HTMLVideoElement>(".live video");
  /** A video is playing there (or about to: it takes a moment to start). */
  const playingNow = () => {
    const v = mainVideo();
    return !!v && !v.ended && (!v.paused || (!!up.peek()?.play && Date.now() - since < 2000));
  };
  const catchUp = () => {
    const m = view.peek()?.current ?? null;
    if (!gone && keyOf(m) !== target) putUp(m, true);
  };
  let seen = false;
  effect(() => {
    const v = view();
    if (!v) return;
    untrack(() => {
      // As it was left: nothing starts by itself.
      if (!seen) {
        seen = true;
        return putUp(v.current, false);
      }
      const id = up.peek()?.m.id;
      const there = v.turns.some((t) => t.says.some((x) => x.media?.id === id));
      if (!there || !playingNow()) return catchUp();
      // One the browser wouldn't start by itself holds nothing up.
      if (keyOf(v.current) !== target) setTimeout(() => !playingNow() && catchUp(), 2500);
    });
  });
  // One ring: what's under way now, or first in line.
  const ringFor = computed(() => {
    const v = view();
    if (!v) return "";
    const sent = v.turns.flatMap((t) =>
      t.says.flatMap((x) => (x.media?.status === "requested" ? [x.media.id] : [])),
    );
    const all = [...sent, ...(v.next?.status === "requested" ? [v.next.id] : [])];
    return all.find((id) => making()[id]?.running) ?? all[0] ?? "";
  });
  const failedLive = computed(() => {
    const n = view()?.next;
    return n && n.status !== "requested" ? n.id : "";
  });
  const place = computed(() => !!view()?.live_on || !!up() || view()?.owed === "look");
  const live = when(place, () =>
    h(
      "div",
      {
        class: "live",
        "class:empty": () => !up(),
        style: () => `--live-h: ${liveHeight.get()}`,
      },
      () => {
        const x = up();
        if (!x)
          return h("span", { class: "muted small" }, () =>
            view()?.describing
              ? "Describing the first picture…"
              : Object.values(making()).some((m) => m.running && !m.loading)
                ? "Making the first picture"
                : "The first picture is on its way",
          );
        const { m, play } = x;
        const shape = `aspect-ratio: ${m.width} / ${m.height}`;
        return untrack(() =>
          m.kind === "video"
            ? h("video", {
                src: url(m),
                controls: true,
                autoplay: play,
                playsinline: true,
                "data-live": m.id,
                style: shape,
                onEnded: catchUp,
              })
            : h("img", {
                src: url(m),
                alt: m.caption,
                "data-live": m.id,
                style: shape,
                onClick: () => openMedia(m),
              }),
        );
      },
      () => {
        const id = ringFor();
        const failed = failedLive();
        const looking = view()?.owed === "look" || !!view()?.describing;
        return untrack(() =>
          id
            ? ring(id)
            : failed
              ? action("↻", () => api.retryMedia(failed).then(load), {
                  class: "chat-ring failed",
                  title: "The next picture couldn't be made. Try again",
                })
              : looking
                ? h("span", { class: "chat-ring unknown", title: "Thinking it up" })
                : null,
        );
      },
    ),
  );

  // What you say or do.
  const inPerson = () => view()?.style === "in_person";
  const box = h("textarea", {
    name: "say",
    autocomplete: "off",
    rows: 1,
    enterkeyhint: "send",
    placeholder: () =>
      editing() ? "Say it differently" : inPerson() ? "Say something" : "Message",
    ...bind(text),
    onKeydown: (e: Event) => key(e as KeyboardEvent),
  });
  // (The stylesheet shows it while there's something to clear.)
  const wipe = h(
    "button",
    {
      class: "chat-icon say-clear",
      name: "clear",
      title: "Clear what you typed",
      "aria-label": "Clear what you typed",
      // The box keeps its focus, or its lack of it: a phone's keyboard stays as it is.
      onPointerdown: (e: Event) => e.preventDefault(),
      onMousedown: (e: Event) => e.preventDefault(),
      onClick: () => {
        text.set("");
        act.set("");
      },
    },
    "✕",
  );
  const actBox = h("input", {
    name: "do",
    autocomplete: "off",
    placeholder: "What you do: reach out your hand",
    ...bind(act),
    onKeydown: (e: Event) => key(e as KeyboardEvent),
  });
  // As tall as what's in it (the most is in the stylesheet). Off the page it measures
  // nothing, so again whenever it comes on or gets another width.
  const fit = () => {
    box.style.height = "auto";
    if (box.scrollHeight) box.style.height = `${box.scrollHeight + 2}px`;
  };
  effect(() => {
    text();
    fit();
  });
  let wide = 0;
  const widths = new ResizeObserver(() => {
    if (box.clientWidth !== wide) {
      wide = box.clientWidth;
      fit();
    }
  });
  widths.observe(box);
  onCleanup(() => widths.disconnect());
  // While they type, no picture starts that would hold up the answer.
  let typing: (() => void) | null = null;
  const stillTyping = () => {
    const at = document.activeElement;
    const on =
      !document.hidden && (at === box || at === actBox) && !!(text.peek() || act.peek()).trim();
    if (on) typing ??= api.chatTyping(chat);
    else {
      typing?.();
      typing = null;
    }
  };
  effect(() => {
    text();
    act();
    stillTyping();
  });
  for (const b of [box, actBox])
    for (const on of ["focus", "blur"]) b.addEventListener(on, stillTyping);
  document.addEventListener("visibilitychange", stillTyping);
  onCleanup(() => {
    document.removeEventListener("visibilitychange", stillTyping);
    typing?.();
  });
  const key = (e: KeyboardEvent) => {
    // On a phone's keyboard Enter is a new line, as in any chat; the button sends.
    if (e.key !== "Enter" || e.shiftKey || e.isComposing) return;
    if (matchMedia("(pointer: coarse)").matches) return;
    e.preventDefault();
    if (full()) send().catch(report);
  };
  const full = () => !!text().trim() || !!act().trim() || !!want();
  const fill = (s: ChatSent) => {
    text.set(s.text ?? "");
    act.set(s.action ?? "");
    if (s.action) doing.set(true);
    // On a phone, focus opens the keyboard and shifts the page: a tap in the box does that.
    if (!matchMedia("(pointer: coarse)").matches) box.focus();
  };
  const edit = (t: ChatTurn) => {
    editing.set(t.id);
    picked.set(null);
    fill(t.sent!);
    box.focus();
  };
  const clear = () => {
    text.set("");
    act.set("");
    want.set(null);
    editing.set(null);
    // Their Do line goes with it: the room is for the messages.
    doing.set(false);
  };
  const send = async () => {
    const w = want.peek();
    const said = text.peek().trim();
    const did = act.peek().trim();
    const x = {
      text: said || did || !w ? said : w === "video" ? "Send me a video." : "Send me a picture.",
      action: did,
      when: nowWords(),
      want: w,
      instead: editing.peek(),
    };
    hush();
    await api.chatSend(chat, x);
    clear();
    follow = true;
    await load();
  };
  const undo = async () => {
    hush();
    const { sent } = await api.chatUndo(chat);
    // What was said comes back to the box, unless something else is in it.
    if (sent && !text.peek().trim() && !act.peek().trim()) fill(sent);
    follow = true;
    await load();
  };
  const asks = (k: ChatWant, label: string, title: string) =>
    h(
      "button",
      {
        class: "tool",
        name: `want-${k}`,
        title,
        "class:on": () => want() === k,
        onClick: () => {
          want.update((w) => (w === k ? null : k));
          tools.set(false);
        },
      },
      label,
    );
  // What's done less often than writing, behind the + beside the box; picking one closes it.
  const tools = signal(false);
  const tool = (label: Child, go: () => unknown, props: Record<string, unknown>) =>
    action(
      label,
      async () => {
        tools.set(false);
        await go();
      },
      { class: "tool", ...props },
    );
  const waitingOn = computed(() => (view()?.owed ? "" : (view()?.front[0] ?? "")));
  const composer = () => {
    const id = waitingOn();
    if (id)
      return untrack(() =>
        h(
          "div",
          { class: "row chat-wait" },
          ring(id),
          h("span", { class: "grow" }, () =>
            making()[id]?.loading
              ? "Getting ready to make it…"
              : making()[id]?.running
                ? "Being made…"
                : "In line to be made…",
          ),
          action("Keep chatting", () => run({ what: "background" }), {
            class: "primary",
            name: "background",
            title: "It goes on in its place in the chat",
          }),
        ),
      );
    return untrack(() => [
      h("div", { class: "suggest" }, () =>
        editing() || text() || act() || tools()
          ? null
          : (view()?.suggest ?? []).map((s) =>
              h(
                "button",
                {
                  class: "chat-chip",
                  title: "Put it in the box, to change or send",
                  onClick: () => fill(s),
                },
                s.action ? h("em", null, s.action, s.text ? " " : "") : null,
                s.text,
              ),
            ),
      ),
      () =>
        editing()
          ? h(
              "div",
              { class: "row small muted" },
              "What you said before is kept beside it.",
              h("button", { class: "link", onClick: clear }, "Never mind"),
            )
          : null,
      () => {
        const w = want();
        return w
          ? h(
              "div",
              { class: "row small muted" },
              w === "video" ? "Asks for a video with this." : "Asks for a picture with this.",
              h("button", { class: "link", onClick: () => want.set(null) }, "Never mind"),
            )
          : null;
      },
      when(
        () => doing() && inPerson(),
        () => actBox,
      ),
      when(tools, toolRow),
      h(
        "div",
        { class: "row say-row" },
        h(
          "button",
          {
            class: "chat-icon",
            name: "tools",
            title: "Pictures, videos, undo and more",
            "aria-label": "Pictures, videos, undo and more",
            "aria-expanded": () => String(tools()),
            "class:on": tools,
            onClick: () => tools.update((t) => !t),
          },
          "+",
        ),
        h("div", { class: "say-box" }, box, wipe, () =>
          view()?.owed === "reply" && !full()
            ? action("■", () => run({ what: "stop" }), {
                class: "chat-icon",
                name: "stop",
                title: "Stop them there",
                "aria-label": "Stop them there",
              })
            : action("➤", send, {
                class: "chat-icon primary",
                name: "send",
                title: "Send",
                "aria-label": "Send",
                disabled: () => !full(),
              }),
        ),
      ),
    ]);
  };
  const now = (video: boolean, label: string, title: string) =>
    tool(label, () => run({ what: "look", video }), {
      name: video ? "video-now" : "picture-now",
      title,
      disabled: () => !!view()?.owed,
    });
  const toolRow = () =>
    h(
      "div",
      { class: "chat-tools" },
      tool("↶ Undo", undo, {
        name: "undo",
        title: "Take back what you last said and all that came of it",
        disabled: () => !view()?.can_undo,
      }),
      () =>
        view()?.can_redo
          ? tool("↷ Redo", () => run({ what: "redo" }).then(clear), {
              name: "redo",
              title: "Put it back",
            })
          : null,
      () =>
        inPerson()
          ? h(
              "button",
              {
                class: "tool",
                name: "doing",
                title: "Do something, with or without words",
                "class:on": doing,
                onClick: () => {
                  tools.set(false);
                  doing.update((d) => !d);
                  if (doing.peek()) actBox.focus();
                  else act.set("");
                },
              },
              "Do",
            )
          : null,
      now(false, "Picture now", "A new picture of this moment, without asking anybody"),
      now(true, "Video now", "A video of this moment, without asking anybody"),
      asks("image", "Ask for picture", "Ask them for a picture, with what you write next"),
      asks("video", "Ask for video", "Ask them for a video, with what you write next"),
      tool("Go on ▸", () => run({ what: "go_on" }), {
        name: "go-on",
        title: "Let them go on without you",
        disabled: () => view()?.owed === "reply",
      }),
    );

  log.append(
    h(
      "div",
      { class: "chat-earlier" },
      when(
        () => (view()?.total ?? 0) > (view()?.turns.length ?? 0),
        () =>
          action(
            "Earlier messages",
            async () => {
              turns += PAGE * 2;
              const from = log.scrollHeight - log.scrollTop;
              follow = false;
              await load();
              log.scrollTop = log.scrollHeight - from;
            },
            { class: "link" },
          ),
      ),
    ),
    list,
    writing,
  );
  // The line under the live picture, dragged to give it more or less of the screen (never
  // more than the whole picture needs at this width).
  const resize = (px: number) => {
    const img = document.querySelector<HTMLElement>(".live :is(img, video)");
    const m = up.peek()?.m;
    if (!img || !m) return;
    const whole = (img.clientWidth * m.height) / m.width;
    liveHeight.set((Math.min(px, whole) / innerHeight) * 100);
  };
  const edge = when(place, () =>
    h("div", {
      class: "live-edge",
      role: "separator",
      tabindex: 0,
      "aria-orientation": "horizontal",
      "aria-label": "Size of the live picture",
      title: "Drag to make the picture larger or smaller",
      onPointerdown: (e: PointerEvent) => {
        const el = e.currentTarget as HTMLElement;
        const img = document.querySelector<HTMLElement>(".live :is(img, video)");
        if (!img) return;
        e.preventDefault();
        const by = img.clientHeight - e.clientY;
        el.setPointerCapture(e.pointerId);
        const move = (x: PointerEvent) => resize(x.clientY + by);
        el.addEventListener("pointermove", move);
        for (const end of ["pointerup", "pointercancel"])
          el.addEventListener(end, () => el.removeEventListener("pointermove", move), {
            once: true,
          });
      },
      onKeydown: (e: KeyboardEvent) => {
        const by = e.key === "ArrowUp" ? -24 : e.key === "ArrowDown" ? 24 : 0;
        const img = document.querySelector<HTMLElement>(".live :is(img, video)");
        if (!by || !img) return;
        e.preventDefault();
        resize(img.clientHeight + by);
      },
    }),
  );
  return h(
    "div",
    { class: "chat" },
    live,
    edge,
    log,
    h("footer", { class: "chat-foot" }, composer),
  );
}
