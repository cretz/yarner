//! Chats at work: what's written and made for them and when, and what the reader does.
//!
//! - What the reader waits on is written first: whatever picture or video is being made
//!   pauses for it, and goes on after.
//! - What was asked for lines up behind, however much of it: only what's on screen counts
//!   (undone, its work is dropped; put back, it's wanted again).
//! - Not waiting on it doesn't cost it its place: what they were sent first is made before
//!   later live pictures. With more of it in line, a live picture gets a turn in between.
//! - Every asking has its number: a reply to one the reader has moved on from never lands.

use super::*;
use crate::chat::*;

/// What's written for a chat.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Work {
    /// What somebody said they send, put in words ([`ChatTurn::sends`]).
    Send,
    Reply,
    /// The live picture alone, in words.
    Look,
    /// What's to be remembered of a chat grown long.
    Remember,
}

/// What the backend still has of a chat: its state after a turn.
#[derive(Clone, Debug)]
pub(super) struct Node {
    session: String,
    /// What it started from: the memory it began with, and the standing instructions.
    from: Option<String>,
    sys: u64,
    node: String,
}

/// Rungs, below what's being written (`prio::WAITING`): spoken lines, the live picture's
/// words, what the reader waits on, the live picture; then what's in the background, in
/// the order it was asked for; then looks.
const VOICE: Priority = 990;
const LOOK: Priority = 980;
const FRONT: Priority = 960;
/// (On the live picture's rung, so neither pauses the other.)
const AHEAD: Priority = 957;
const LIVE: Priority = 955;
const REMEMBER_SOON: Priority = 720;
const BACKGROUND: Priority = 700;
const LOOKS: Priority = 400;

/// The longest a reply runs (tokens).
const REPLY_TOKENS: u32 = 1800;
const MEMORY_TOKENS: u32 = 900;

fn to_make(m: &Media) -> bool {
    m.status == MediaStatus::Requested || m.made.redo.is_some()
}

/// The first turn in `path` with something said to be sent and not yet in words. A live
/// picture only while it's on and nothing newer took its place.
fn to_describe(s: &ChatState, path: &[&ChatTurn]) -> Option<usize> {
    let live = |t: &ChatTurn| {
        t.live.is_some() || (t.sends.as_ref()).is_some_and(|x| x.kind == MediaKind::Image)
    };
    let newest = path.iter().rposition(|t| live(t));
    path.iter().enumerate().position(|(i, t)| {
        (t.sends.as_ref()).is_some_and(|x| !x.who.is_empty() || (s.live && newest == Some(i)))
    })
}

/// What to write next for a chat, and how soon.
fn to_write(st: &State, s: &ChatState) -> Option<(Work, Priority)> {
    let g = &st.graph;
    let path = g.chats.path(s.tip.as_deref());
    let written = path.iter().any(|t| t.theirs());
    let grown = grown(&g.chats, &path);
    match s.owed {
        // Past twice the length, writing down what there is can't wait any longer.
        Some(_) if written && grown > 2 * LONG => Some((Work::Remember, prio::WAITING)),
        Some(Owed::Reply) => Some((Work::Reply, prio::WAITING)),
        Some(Owed::Look) => Some((Work::Look, LOOK)),
        // Right after the reply, with the text model still there; after the next one, if the
        // reader writes on meanwhile.
        None if to_describe(s, &path).is_some() => Some((Work::Send, prio::WAITING)),
        None if written && grown > LONG => Some((Work::Remember, REMEMBER_SOON)),
        None => None,
    }
}

/// The live picture has been due since before the last one sent was made: it's next.
fn live_turn_now(st: &State, s: &ChatState, path: &[&ChatTurn]) -> bool {
    let due = path
        .iter()
        .rev()
        .filter_map(|t| st.graph.media.get(t.live_alone()?))
        .take_while(|m| m.status != MediaStatus::Ready)
        .filter(|m| s.live && to_make(m))
        .map(|m| m.at)
        .min();
    due.zip(st.chat_sent_made.get(&s.id))
        .is_some_and(|(due, made)| due <= *made)
}

pub(super) fn wants(st: &State) -> Vec<Want> {
    let g = &st.graph;
    let mut v: Vec<(Want, u64)> = Vec::new();
    let mut media = |m: &Media, priority: Priority| {
        v.push((
            Want {
                key: TaskKey::Media {
                    media: m.id.clone(),
                },
                kind: job_kind(m),
                priority,
                path: vec![],
                soon: true,
            },
            m.at,
        ));
    };
    for m in g.media.values().filter(|m| m.beat.is_none() && to_make(m)) {
        media(m, prio::SETUP_MEDIA);
    }
    // Chats with anything to make.
    let busy: HashSet<&str> = g
        .media
        .values()
        .filter(|m| to_make(m))
        .filter_map(|m| g.chats.turns.get(m.beat.as_ref()?))
        .map(|t| t.chat.as_str())
        .collect();
    for s in g
        .chats
        .states
        .values()
        .filter(|s| busy.contains(s.id.as_str()))
    {
        let path = g.chats.path(s.tip.as_deref());
        // While they type, nothing starts that they aren't waiting on: a message sent just
        // as a picture starts waits until it's far enough along to pause (30 s once). What's
        // under way goes on.
        let typing = st.typing.contains_key(&s.id);
        let get = |id: &MediaId| {
            g.media.get(id).filter(|m| {
                let key = || TaskKey::Media {
                    media: m.id.clone(),
                };
                to_make(m) && (!typing || s.front.contains(&m.id) || st.tasks.contains_key(&key()))
            })
        };
        let under_way = |m: &Media| {
            st.tasks.contains_key(&TaskKey::Media {
                media: m.id.clone(),
            })
        };
        let mut lined: Vec<&Media> = Vec::new();
        for t in &path {
            for m in t.says.iter().filter_map(|x| get(x.media.as_ref()?)) {
                if s.front.contains(&m.id) && s.owed.is_none() {
                    media(m, FRONT);
                } else {
                    lined.push(m);
                }
            }
        }
        lined.sort_by_key(|m| (!under_way(m), m.at));
        let live_turn_now = live_turn_now(st, s, &path);
        for (i, m) in lined.into_iter().enumerate() {
            let first = i == 0 && (under_way(m) || !live_turn_now);
            media(m, if first { AHEAD } else { BACKGROUND });
        }
        // Only the latest is said aloud, in order.
        if let Some(t) = path.last().filter(|t| t.theirs()) {
            for (i, m) in t
                .says
                .iter()
                .filter_map(|x| get(x.voice.as_ref()?))
                .enumerate()
            {
                media(m, VOICE - (i as Priority).min(9));
            }
        }
        if !s.live {
            continue;
        }
        // One live picture at a time: the one being made is finished, then the newest.
        let lives: Vec<&Media> = path
            .iter()
            .rev()
            .filter_map(|t| get(t.live_alone()?))
            .collect();
        let going = lives.iter().find(|m| under_way(m));
        if let Some(m) = going.or(lives.first()) {
            media(m, LIVE);
        }
        if let Some(t) = live_turn(&path)
            && t.live
                .as_ref()
                .and_then(|m| g.media.get(m))
                .is_some_and(|m| m.status == MediaStatus::Ready)
        {
            for m in t.looks.iter().filter_map(|l| get(&l.media)) {
                media(m, LOOKS);
            }
        }
    }
    for s in g.chats.states.values() {
        if let Some((what, priority)) = to_write(st, s) {
            v.push((
                Want {
                    key: TaskKey::Chat {
                        chat: s.id.clone(),
                        what,
                        // (The same one, whatever is asked meanwhile.)
                        ask: if what == Work::Send { 0 } else { s.ask },
                    },
                    kind: JobKind::Text,
                    priority,
                    path: vec![],
                    soon: true,
                },
                s.at,
            ));
        }
    }
    v.sort_by_key(|(w, at)| (std::cmp::Reverse(w.priority), *at));
    v.into_iter().map(|(w, _)| w).collect()
}

/// A picture or video is made (or given up on): if it was sent in a chat, the live picture
/// that waited for it is next.
pub(super) fn made(e: &Engine, m: &Media) {
    let mut st = e.st();
    let sent_in = m
        .beat
        .as_ref()
        .and_then(|b| st.graph.chats.turns.get(b))
        .filter(|t| t.says.iter().any(|x| x.media.as_ref() == Some(&m.id)))
        .map(|t| t.chat.clone());
    if let Some(chat) = sent_in {
        st.chat_sent_made.insert(chat, now_ms());
    }
}

/// Nobody will see it: its turn isn't on screen, or it was deleted, or it's too late to
/// say aloud, or it's another look of a live picture that isn't the newest any more. (That
/// picture itself is still finished.)
pub(super) fn unwanted(g: &Graph, media: &str) -> bool {
    let Some(m) = g.media.get(media) else {
        return true;
    };
    let Some(t) = m.beat.as_ref().and_then(|b| g.chats.turns.get(b)) else {
        return m.beat.is_some();
    };
    let Some(s) = g.chats.states.get(&t.chat) else {
        return true;
    };
    let path = g.chats.path(s.tip.as_deref());
    let id = &m.id;
    !path.iter().any(|x| x.id == t.id)
        || (t.says.iter().any(|x| x.voice.as_ref() == Some(id)) && s.tip.as_ref() != Some(&t.id))
        || (!s.live && t.live_alone() == Some(id))
        || (t.looks.iter().any(|l| &l.media == id)
            && (!s.live || live_turn(&path).is_none_or(|x| x.id != t.id)))
}

/// Chats waiting on something nothing is done about (should be none).
pub(super) fn stalls(st: &State) -> Vec<String> {
    let now = std::time::Instant::now();
    let mut out: Vec<String> = st
        .graph
        .chats
        .states
        .values()
        .filter(|s| {
            let path = st.graph.chats.path(s.tip.as_deref());
            s.owed.is_some() || to_describe(s, &path).is_some()
        })
        .filter(|s| {
            let mine = |k: &TaskKey| matches!(k, TaskKey::Chat { chat, .. } if chat == &s.id);
            !st.tasks.keys().any(mine) && !st.failures.iter().any(|(k, f)| mine(k) && now < f.1)
        })
        .map(|s| format!("{}: nothing written ({:?})", s.id, to_write(st, s)))
        .collect();
    out.sort();
    out
}

/// What a chat's work is, for the reader.
pub(super) fn label(g: &Graph, k: &TaskKey) -> Option<String> {
    match k {
        TaskKey::Chat { chat, what, .. } => {
            let name = g.chats.states.get(chat).map_or("a chat", |s| &s.name);
            Some(match what {
                Work::Reply => format!("Writing back in {name}"),
                Work::Look | Work::Send => format!("Picturing {name}"),
                Work::Remember => format!("Remembering {name} so far"),
            })
        }
        TaskKey::Media { media } => {
            let m = g.media.get(media)?;
            let t = g.chats.turns.get(m.beat.as_ref()?)?;
            let name = g.chats.states.get(&t.chat).map_or("a chat", |s| &s.name);
            let who = t
                .says
                .iter()
                .find(|s| s.media.as_ref() == Some(media))
                .and_then(|s| s.who.clone());
            Some(match (m.kind, who) {
                (MediaKind::Audio, _) => format!("{}'s voice in {name}", m.caption),
                (MediaKind::Video, Some(w)) => format!("A video from {w} in {name}"),
                (_, Some(w)) => format!("A picture from {w} in {name}"),
                _ if t.live.as_ref() == Some(media) => format!("The live picture in {name}"),
                _ => format!("Another look for the live picture in {name}"),
            })
        }
        _ => None,
    }
}

/// The settings something in a chat is made with: its scenario's.
pub(super) fn settings_of(g: &Graph, m: &Media) -> Option<Settings> {
    let t = g.chats.turns.get(m.beat.as_ref()?)?;
    Some(g.chats.starts.get(&t.chat)?.scenario.settings.clone())
}

fn new_media(
    turn: &str,
    kind: MediaKind,
    words: &str,
    objects: Vec<String>,
    refs: Vec<MediaId>,
    s: &Settings,
) -> Media {
    let (width, height) = s.size_for(kind);
    Media {
        made: Default::default(),
        after: None,
        id: new_id("m"),
        kind,
        status: MediaStatus::Requested,
        blob: None,
        last_frame: None,
        mime: None,
        caption: words.into(),
        objects,
        prompt: words.into(),
        refs,
        width,
        height,
        beat: Some(turn.into()),
        error: None,
        at: now_ms(),
        detailed: true,
        seconds: (kind == MediaKind::Video).then_some(s.chat.chat_video_secs.clamp(1.0, 15.0)),
        made_secs: None,
        audio: None,
    }
}

/// The turn a reply makes, with what's to be made for it (a picture asked for comes only
/// if they send one: they can say no). `None`: nothing in it to show.
fn turn_of(
    g: &Graph,
    s: &ChatState,
    raw: &str,
    done: bool,
    look: bool,
) -> Option<(ChatTurn, Vec<Media>, Option<String>)> {
    let start = g.chats.starts.get(&s.id)?;
    let sc = &start.scenario;
    let path = g.chats.path(s.tip.as_deref());
    let cast = g.chats.cast(&s.id, &path);
    let names: Vec<String> = cast.iter().map(|c| c.name.clone()).collect();
    let mut r = parse(raw, &names, sc.you(), done);
    if look {
        // Whatever came is the picture (or video) in words.
        let all = || {
            let t = raw.trim();
            let t = t.split_once(']').map_or(t, |(_, t)| t).trim();
            (!t.is_empty()).then(|| (t.to_string(), false))
        };
        let filmed = r.says.drain(..).find(|x| x.kind != SaidKind::Words);
        r.live = r.live.or(filmed.map(|x| (x.text, false))).or_else(all);
        // One of its own: from nobody, and the live picture stays as it is.
        if let Some(kind) = s.want {
            r.looks.clear();
            r.says.extend(r.live.take().map(|(text, _)| {
                Said {
                    who: path
                        .last()
                        .and_then(|t| Some(t.sends.as_ref()?.who.clone())),
                    kind: match kind {
                        MediaKind::Video => SaidKind::Video,
                        _ => SaidKind::Picture,
                    },
                    text,
                    tone: None,
                }
            }));
        }
        r.suggest.clear();
        r.title = None;
    }
    let sends = r.sends.take().filter(|_| !look).map(|(who, kind)| {
        let offered = |k| may_send(&sc.settings, &path, g, k);
        let video = offered(MediaKind::Video);
        let asked = s.want.is_some() || !(video || offered(MediaKind::Image));
        Sends {
            who,
            // (Offered a picture only, it's a picture.)
            kind: if asked || video {
                kind
            } else {
                MediaKind::Image
            },
            asked,
            elsewhere: false,
        }
    });
    // The live picture changes: the same way, unless something sent will be the live one.
    // (Words it came with already are too few to paint from: they're only read again.)
    let sends = sends.or(r.live.take_if(|_| !look).filter(|_| s.live).map(|x| Sends {
        who: String::new(),
        kind: MediaKind::Image,
        asked: false,
        elsewhere: x.1,
    }));
    // The picture on its way will be the live one.
    if (sends.as_ref()).is_some_and(|x| x.kind == MediaKind::Image) {
        r.live = None;
    }
    let id = new_id("t");
    let mut media: Vec<Media> = Vec::new();
    let mut says = Vec::new();
    // Only as often as the author wants them. (With nothing else in the reply, it stands.)
    let words = r.says.iter().any(|x| x.kind == SaidKind::Words);
    // Read again as it was sent, not as it was written.
    let mut raw = raw.trim().to_string();
    let mut other = false;
    let may = |k| !words || may_send(&sc.settings, &path, g, k);
    for x in r.says {
        let unasked = x.kind != SaidKind::Words && s.want.is_none();
        let kind = match x.kind {
            // One video too many: a picture of it, where those may come.
            SaidKind::Video if unasked && !may(MediaKind::Video) => {
                other = true;
                if !may(MediaKind::Image) {
                    continue;
                }
                MediaKind::Image
            }
            SaidKind::Picture if unasked && !may(MediaKind::Image) => {
                other = true;
                continue;
            }
            SaidKind::Words => {
                let voice = x
                    .who
                    .as_ref()
                    .filter(|_| sc.settings.chat.chat_voices)
                    .and_then(|w| cast.iter().find(|c| &c.name == w && c.talks))
                    .and_then(|o| {
                        let l = Line {
                            speaker: Some(o.name.clone()),
                            text: spoken(&x.text),
                            tone: x.tone.clone(),
                        };
                        line_audio(g, o, &l, &id, now_ms())
                    });
                says.push(Say {
                    who: x.who,
                    text: x.text,
                    media: None,
                    voice: voice.as_ref().map(|m| m.id.clone()),
                    unasked: false,
                });
                media.extend(voice);
                continue;
            }
            SaidKind::Picture => MediaKind::Image,
            SaidKind::Video => MediaKind::Video,
        };
        // Cut off before its words were all there: never sent.
        if x.text.trim().is_empty() {
            continue;
        }
        let seen = in_view(&x.text, x.who.as_deref(), &cast);
        let m = new_media(&id, kind, &x.text, seen, vec![], &sc.settings);
        says.push(Say {
            who: x.who.or_else(|| names.first().filter(|_| !look).cloned()),
            text: String::new(),
            media: Some(m.id.clone()),
            voice: None,
            unasked,
        });
        media.push(m);
    }
    if other {
        raw = without_sent(&raw).0;
        for (x, m) in says
            .iter()
            .filter_map(|x| Some((x, media.iter().find(|m| Some(&m.id) == x.media.as_ref())?)))
        {
            let kind = if m.kind == MediaKind::Video {
                "video"
            } else {
                "picture"
            };
            let who = x.who.as_deref().unwrap_or_default();
            raw.push_str(&format!("\n[{who}: {kind}] {}", m.caption));
        }
    }
    let mut live = None;
    let mut looks = Vec::new();
    let mut show = None;
    if s.live {
        let sent = media.iter().rev().find(|m| m.kind == MediaKind::Image);
        if let Some(m) = sent {
            // One picture of a moment is enough: what somebody sends is the live one too.
            live = Some(m.id.clone());
        } else if let Some((words, elsewhere)) = r.live {
            let before = live_now(g, &path).filter(|_| !elsewhere);
            let mut seen = in_view(&words, None, &cast);
            // On a call with one person, it's them.
            if seen.is_empty() && cast.len() == 1 {
                seen = names.clone();
            }
            let m = new_media(
                &id,
                MediaKind::Image,
                &words,
                seen.clone(),
                before.into_iter().collect(),
                &sc.settings,
            );
            for (name, words) in r.looks {
                let l = new_media(
                    &id,
                    MediaKind::Image,
                    &words,
                    seen.clone(),
                    vec![m.id.clone()],
                    &sc.settings,
                );
                looks.push(Look {
                    name,
                    media: l.id.clone(),
                });
                media.push(l);
            }
            live = Some(m.id.clone());
            media.push(m);
        } else if let Some(n) = r.show {
            show = ready_looks(g, &path)
                .into_iter()
                .find(|l| l.name == n)
                .map(|l| l.media);
        }
    }
    if says.is_empty() && live.is_none() && show.is_none() && sends.is_none() {
        return None;
    }
    Some((
        ChatTurn {
            id,
            chat: s.id.clone(),
            parent: s.tip.clone(),
            at: now_ms(),
            says,
            live,
            looks,
            show,
            suggest: r.suggest,
            sends: sends.filter(|_| media.iter().all(|m| m.kind == MediaKind::Audio)),
            raw,
            now: (r.wears.into_iter().map(|x| (x, WEARS)))
                .chain(r.places.into_iter().map(|x| (x, PLACE)))
                .map(|((who, what), k)| (who, [(k.to_string(), what)].into()))
                .collect(),
            ..Default::default()
        },
        media,
        r.title,
    ))
}

/// The looks of the live picture on screen that are made.
fn ready_looks(g: &Graph, path: &[&ChatTurn]) -> Vec<Look> {
    live_turn(path)
        .map(|t| {
            t.looks
                .iter()
                .filter(|l| {
                    g.media
                        .get(&l.media)
                        .is_some_and(|m| m.status == MediaStatus::Ready)
                })
                .cloned()
                .collect()
        })
        .unwrap_or_default()
}

pub(super) async fn run(
    e: &Engine,
    key: &TaskKey,
    chat: &str,
    what: Work,
    ask: u64,
) -> std::result::Result<(), String> {
    let out = write(e, key, chat, what, ask).await;
    // Nothing of a reply that didn't come stays on screen.
    let left = {
        let mut st = e.st();
        what != Work::Remember
            && st
                .graph
                .chats
                .states
                .get(chat)
                .is_some_and(|s| s.ask == ask)
            && st.chat_drafts.remove(chat).is_some()
    };
    if left {
        e.emit(Event::Chat { chat: chat.into() });
    }
    out
}

/// The last turn on the path the backend still has the conversation up to, and where.
fn held(
    st: &State,
    path: &[&ChatTurn],
    start: usize,
    session: Option<&str>,
    from: &Option<String>,
    sys: u64,
) -> Option<(usize, String)> {
    let now = session?;
    path.iter()
        .enumerate()
        .skip(start)
        .rev()
        .find_map(|(i, t)| {
            st.chat_nodes
                .get(&t.id)
                .filter(|n| n.session == now && &n.from == from && n.sys == sys)
                .map(|n| (i, n.node.clone()))
        })
}

async fn write(
    e: &Engine,
    key: &TaskKey,
    chat: &str,
    what: Work,
    ask: u64,
) -> std::result::Result<(), String> {
    let (model, think) = {
        let st = e.st();
        let Some(c) = st.graph.chats.starts.get(chat) else {
            return Ok(());
        };
        let s = &c.scenario.settings;
        (s.text_model.clone(), s.story.think)
    };
    let mut gone = 0;
    loop {
        let session = session_for(e, &model).await;
        let (messages, from, sys, seg, tip) = {
            let mut st = e.st();
            if !matches!(what, Work::Remember | Work::Send) {
                st.chat_drafts.remove(chat);
            }
            let g = &st.graph;
            let (Some(c), Some(s)) = (g.chats.starts.get(chat), g.chats.states.get(chat)) else {
                return Ok(());
            };
            if what != Work::Send && s.ask != ask {
                return Ok(());
            }
            let mut path = g.chats.path(s.tip.as_deref());
            let mut s = s.clone();
            if what == Work::Send {
                // As things were when it was said.
                let Some(i) = to_describe(&s, &path) else {
                    return Ok(());
                };
                path.truncate(i + 1);
                s.want = (path[i].sends.as_ref())
                    .filter(|x| !x.who.is_empty())
                    .map(|x| x.kind);
            }
            if what == Work::Remember {
                // Up to the last reply: what the reader just sent is answered after.
                while path.last().is_some_and(|t| !t.theirs()) {
                    path.pop();
                }
            }
            let tip = path.last().map(|t| t.id.clone());
            let cast = g.chats.cast(chat, &path);
            let (start, memory) = segment(&g.chats, &path);
            let seg = memory.map(|m| m.turn.clone());
            let sys = context::hash_text(&system(&c.scenario, s.live));
            let held = held(&st, &path, start, session.as_deref(), &seg, sys);
            let a = Ask {
                scenario: &c.scenario,
                cast: &cast,
                path: &path,
                memory,
                state: &s,
                owed: if matches!(what, Work::Look | Work::Send) {
                    Owed::Look
                } else {
                    Owed::Reply
                },
                looks: ready_looks(g, &path).into_iter().map(|l| l.name).collect(),
                may: (
                    may_send(&c.scenario.settings, &path, g, MediaKind::Image),
                    may_send(&c.scenario.settings, &path, g, MediaKind::Video),
                ),
            };
            let at = held.as_ref().map_or(start, |(i, _)| i + 1);
            let mut m = messages(&a, at, held.is_none());
            if what == Work::Remember
                && let Some(last) = m.last_mut()
            {
                last.content = REMEMBER.into();
            }
            (m, held.map(|h| h.1), sys, seg, tip)
        };
        let Some(tip) = tip.or((what != Work::Remember).then(String::new)) else {
            return Ok(());
        };
        let resumed = from.is_some();
        let sent = messages.len();
        let req = TextRequest {
            model: model.clone(),
            messages,
            max_tokens: Some(if what == Work::Remember {
                MEMORY_TOKENS
            } else {
                REPLY_TOKENS
            }),
            temperature: Some(if what == Work::Remember { 0.4 } else { 0.9 }),
            think,
            session: session.clone().map(|s| SessionRef { session: s, from }),
            ..Default::default()
        };
        let t0 = std::time::Instant::now();
        let mut first = None;
        let mut shown = None::<std::time::Instant>;
        let priority = e.st().tasks.get(key).map(|t| t.priority).unwrap_or(0);
        let result = run_job_streaming(e, key, Job::Text(req), &mut |piece: &str| {
            if what != Work::Reply {
                return;
            }
            let says = {
                let mut st = e.st();
                // Cut in on: what comes after isn't theirs any more.
                if st.graph.chats.states.get(chat).is_none_or(|s| s.ask != ask) {
                    return;
                }
                st.chat_drafts
                    .entry(chat.to_string())
                    .or_default()
                    .push_str(piece);
                first.get_or_insert_with(|| t0.elapsed().as_secs_f64());
                // Every piece, unless they come faster than anyone sees.
                if shown.is_some_and(|t| t.elapsed() < Duration::from_millis(60)) {
                    return;
                }
                shown = Some(std::time::Instant::now());
                draft(&st, chat)
            };
            e.emit(Event::ChatDraft {
                chat: chat.into(),
                says,
            });
        })
        .await;
        let mut stat = TextStat {
            wall_secs: t0.elapsed().as_secs_f64(),
            first_line_secs: first,
            resumed,
            messages: sent,
            priority,
            gone: matches!(result, Err(BackendError::SessionGone)),
            ..TextStat::default()
        };
        if let Ok(JobOutput::Text(t)) = &result {
            stat.prefill_secs = t.prefill_secs;
            stat.decode_secs = t.decode_secs;
            stat.prompt_tokens = t.prompt_tokens;
            stat.generated_tokens = t.generated_tokens;
        }
        if !matches!(result, Err(BackendError::Cancelled)) {
            e.record_text(stat);
        }
        let resp = match result {
            Ok(JobOutput::Text(t)) => t,
            Ok(_) => return Err("backend returned media for a text job".into()),
            Err(BackendError::SessionGone) if gone < 2 => {
                gone += 1;
                let mut st = e.st();
                st.chat_nodes.clear();
                // Not only the place in it: the whole session.
                if gone > 1 || !resumed {
                    st.session = None;
                }
                continue;
            }
            Err(err) => return Err(err.to_string()),
        };
        if what == Work::Remember {
            let text = resp.content.trim().to_string();
            if text.is_empty() {
                return Err("nothing was written down".into());
            }
            // Deleted meanwhile: nothing to remember.
            if e.st().graph.chats.turns.contains_key(&tip) {
                e.write(Record::ChatMemory(ChatMemory {
                    chat: chat.into(),
                    turn: tip,
                    text,
                }))
                .map_err(|x| x.to_string())?;
                diag!(event = "chat_memory");
                e.emit(Event::Chat { chat: chat.into() });
            }
            return Ok(());
        }
        if what == Work::Send {
            return land_sent(e, chat, &tip, &resp.content);
        }
        return land(e, chat, what, ask, &resp, session, seg, sys);
    }
}

/// A reply written: it's the chat's next turn, unless the reader has moved on.
#[allow(clippy::too_many_arguments)]
fn land(
    e: &Engine,
    chat: &str,
    what: Work,
    ask: u64,
    resp: &crate::backend::TextResponse,
    session: Option<String>,
    from: Option<String>,
    sys: u64,
) -> std::result::Result<(), String> {
    let _one = e.inner.edits.lock().expect("edits");
    let (turn, media, state) = {
        let mut st = e.st();
        let g = &st.graph;
        let Some(mut s) = g.chats.states.get(chat).cloned() else {
            return Ok(());
        };
        if s.ask != ask || s.owed.is_none() {
            return Ok(());
        }
        let raw = if what == Work::Look {
            tidy_sent(
                &resp.content,
                &Sends {
                    who: String::new(),
                    kind: s.want.unwrap_or(MediaKind::Image),
                    asked: false,
                    elsewhere: false,
                },
            )
        } else {
            resp.content.clone()
        };
        let Some((turn, media, title)) = turn_of(g, &s, &raw, true, what == Work::Look) else {
            return Err("no lines in what the model wrote".into());
        };
        let live = |t: &ChatTurn| {
            t.live.is_some() || (t.sends.as_ref()).is_some_and(|x| x.kind == MediaKind::Image)
        };
        let pictured = live(&turn) || g.chats.path(s.tip.as_deref()).iter().any(|t| live(t));
        s.tip = Some(turn.id.clone());
        s.redo.clear();
        // Only what they asked someone for is waited on: what comes unasked, or was taken of
        // the moment, holds nothing up.
        s.front = match s.want.take() {
            Some(_) if what == Work::Reply => {
                turn.says.iter().filter_map(|x| x.media.clone()).collect()
            }
            _ => vec![],
        };
        if unnamed(&s.name)
            && let Some(t) = title
        {
            s.name = t;
        }
        s.owed = (s.live && !pictured).then_some(Owed::Look);
        s.ask += 1;
        s.at = now_ms();
        // (With something sent in it, it's read again without that: see `without_sent`.)
        let sent = (without_sent(&resp.content).1.iter()).any(|x| !x.starts_with(ON_SCREEN));
        if let (Some(session), Some(node), false) = (session, resp.session_node.clone(), sent) {
            st.chat_nodes.insert(
                turn.id.clone(),
                Node {
                    session,
                    from,
                    sys,
                    node,
                },
            );
        }
        st.chat_drafts.remove(chat);
        (turn, media, s)
    };
    diag!(
        event = "chat_turn",
        says = turn.says.len(),
        media = media.len(),
        live = turn.live.is_some(),
        looks = turn.looks.len(),
        show = turn.show.is_some(),
        suggest = turn.suggest.len(),
    );
    commit(e, Some(turn), media, state).map_err(|x| x.to_string())
}

/// What somebody sends is in words: it goes in the reply it was said in (its answers to
/// pick from, and another try at it, stay where they are) and gets in line.
fn land_sent(e: &Engine, chat: &str, turn: &str, raw: &str) -> std::result::Result<(), String> {
    let _one = e.inner.edits.lock().expect("edits");
    let (whole, media, state) = {
        let st = e.st();
        let g = &st.graph;
        let (Some(s), Some(t)) = (g.chats.states.get(chat), g.chats.turns.get(turn)) else {
            return Ok(());
        };
        let Some(sends) = t.sends.clone() else {
            return Ok(());
        };
        let then = ChatState {
            tip: Some(t.id.clone()),
            want: (!sends.who.is_empty()).then_some(sends.kind),
            ..s.clone()
        };
        let Some((mut new, mut media, _)) = turn_of(g, &then, &tidy_sent(raw, &sends), true, true)
        else {
            return Err("no lines in what the model wrote".into());
        };
        let (mut whole, mut s) = (t.clone(), s.clone());
        for m in &mut media {
            m.beat = Some(whole.id.clone());
        }
        if sends.asked && s.tip.as_ref() == Some(&whole.id) && s.owed.is_none() {
            s.front = media.iter().map(|m| m.id.clone()).collect();
        }
        whole.sends = None;
        whole.says.append(&mut new.says);
        for x in whole.says.iter_mut().filter(|x| x.media.is_some()) {
            x.unasked = !sends.asked;
        }
        whole.live = new.live.or(whole.live);
        whole.looks.append(&mut new.looks);
        whole.now.append(&mut new.now);
        whole.raw = format!("{}\n{}", whole.raw, new.raw);
        (whole, media, s)
    };
    diag!(event = "chat_sent", asked = !state.front.is_empty());
    commit(e, Some(whole), media, state).map_err(|x| x.to_string())
}

fn commit(e: &Engine, turn: Option<ChatTurn>, media: Vec<Media>, state: ChatState) -> Result<()> {
    let chat = state.id.clone();
    // What went wrong with an asking that's over is over too.
    e.st().failures.retain(
        |k, _| !matches!(k, TaskKey::Chat { chat, ask, .. } if chat == &state.id && *ask != state.ask),
    );
    e.write_all(
        media
            .into_iter()
            .map(Record::Media)
            .chain(turn.map(Record::ChatTurn))
            .chain([Record::ChatState(state)]),
    )?;
    e.emit(Event::Chat { chat });
    e.wake();
    Ok(())
}

fn says_of(raw: &str, names: &[String], you: &str) -> Vec<SayView> {
    parse(raw, names, you, false)
        .says
        .into_iter()
        .map(|x| SayView {
            who: x.who,
            coming: match x.kind {
                SaidKind::Words => None,
                SaidKind::Picture => Some(MediaKind::Image),
                SaidKind::Video => Some(MediaKind::Video),
            },
            text: if x.kind == SaidKind::Words {
                x.text
            } else {
                String::new()
            },
            media: None,
            gone: false,
            error: None,
            voice: None,
        })
        .collect()
}

/// As much of the reply being written as has come.
fn draft(st: &State, chat: &str) -> Vec<SayView> {
    let g = &st.graph;
    let (Some(raw), Some(c)) = (st.chat_drafts.get(chat), g.chats.starts.get(chat)) else {
        return vec![];
    };
    let names: Vec<String> = g
        .chats
        .cast(chat, &g.chats.on(chat))
        .into_iter()
        .map(|o| o.name)
        .collect();
    says_of(raw, &names, c.scenario.you())
}

/// Makes a chat's picture or video: from its scenario as it was, everyone in it from
/// their own pictures. `None`: not a chat's.
pub(super) async fn run_media(
    e: &Engine,
    key: &TaskKey,
    media: &str,
) -> Option<std::result::Result<(), String>> {
    let (m, job, sent, blobs, voices) = {
        let st = e.st();
        let g = &st.graph;
        let m = g.media.get(media)?.clone();
        let t = g.chats.turns.get(m.beat.as_ref()?)?;
        if !to_make(&m) {
            return Some(Ok(()));
        }
        let sc = &g.chats.starts.get(&t.chat)?.scenario;
        let s = &sc.settings;
        let mut cast = g.chats.everyone(&t.chat, &g.chats.path(Some(&t.id)));
        // Their setup picture is who they are, not what they have on by now (2026-12-26:
        // its outfit came back in every photo). Unless the author said what it's for.
        for o in &mut cast {
            for r in o.refs.iter_mut().filter(|r| r.use_for.trim().is_empty()) {
                r.use_for = format!(
                    "exactly what {} looks like, the same face, skin, hair and build, whatever another picture shows or the words say; not the clothes, pose, place, light or framing, which are as described here",
                    o.name
                );
            }
        }
        let video = m.kind == MediaKind::Video;
        let (plain, with_refs) = if video {
            (&s.story.video_model, &s.video_ref_model)
        } else {
            (&s.image_model, &s.image_edit_model)
        };
        let (max, tag) = match st.models.iter().find(|c| &c.id == with_refs) {
            Some(c) => (c.max_refs as usize, c.ref_tag.clone()),
            None => (refs_accepted(with_refs), default_tag(with_refs)),
        };
        // From the live picture before it, or (a look) the one it's a look of.
        let mut from = m.clone();
        if max > 0 && !m.refs.is_empty() {
            from.prompt = if t.live.as_ref() == Some(&m.id) {
                format!(
                    "A moment after <Picture 1>, in the same place and the same clothes unless this says otherwise: {}",
                    m.prompt
                )
            } else {
                format!(
                    "Exactly <Picture 1>: the same place, light, framing, people and clothes. Only this is different: {}",
                    m.prompt
                )
            };
        }
        let (refs, mut prompt) = resolve_refs(g, &from, &cast, max, tag.as_deref(), &[]);
        // Said first: from a picture of each, the model made one person of two (her face, his
        // beard and hat; 2026-12-26).
        if m.objects.len() > 1 {
            prompt = format!(
                "{} different people, all in the same picture, each with only their own face, hair and clothes: {}.\n\n{prompt}",
                m.objects.len(),
                m.objects.join(", ")
            );
        }
        // Those in it with no picture of their own are described.
        let described: Vec<String> = cast
            .iter()
            .filter(|o| m.objects.contains(&o.name) && !o.description.trim().is_empty())
            .filter(|o| !o.refs.iter().any(|r| refs.contains(&r.media)))
            .map(|o| format!("{}: {}", o.name, o.description.trim()))
            .collect();
        // What everyone in it has on by now, kept from when it was last said (a look: as in
        // the picture it's of).
        let path = g.chats.path(Some(&t.id));
        let now = looks_now(&path);
        let on: Vec<String> = m
            .objects
            .iter()
            .filter(|_| !t.looks.iter().any(|l| l.media == m.id))
            .filter_map(|n| {
                let a = now.iter().find(|(k, _)| same_name(k, n))?.1.get(WEARS)?;
                Some(format!("{n} wears: {a}"))
            })
            .collect();
        if !on.is_empty() {
            prompt = format!("{}\n\n{}", prompt.trim_end(), on.join("\n"));
        }
        if !described.is_empty() {
            prompt = format!("{}\n\nIn it: {}", prompt.trim_end(), described.join(" "));
        }
        prompt = unnamed_viewer(&prompt, sc.you());
        let style = sc.prompt(STYLE_PROMPT);
        if !style.is_empty() {
            prompt = format!("{}\n\nStyle: {style}", prompt.trim_end());
        }
        let model = if refs.is_empty() { plain } else { with_refs }.clone();
        // Their voices, in a video that takes them (only beside pictures: the model's rule).
        let mut voices: Vec<String> = vec![];
        if video && !refs.is_empty() {
            let cap = st.models.iter().find(|c| c.id == model);
            let room = cap.map_or(0, |c| c.max_ref_audios as usize);
            let tag = cap
                .and_then(|c| c.audio_tag.clone())
                .unwrap_or_else(|| "<Audio {n}>".into());
            for o in cast
                .iter()
                .filter(|o| o.talks && m.objects.contains(&o.name))
            {
                let clip = o
                    .voice
                    .as_ref()
                    .and_then(|v| v.delivery(None)?.clip.as_ref())
                    .and_then(|c| g.media.get(c))
                    .filter(|c| c.status == MediaStatus::Ready)
                    .and_then(|c| c.blob.clone());
                if let Some(c) = clip.filter(|_| voices.len() < room) {
                    voices.push(c);
                    prompt = format!(
                        "{}\n\n{} is the voice-timbre reference for {}.",
                        prompt.trim_end(),
                        tag.replace("{n}", &voices.len().to_string()),
                        o.name
                    );
                }
            }
        }
        if let Some(own) = m.made.redo.as_ref().and_then(|r| r.prompt.clone()) {
            prompt = own;
        }
        let loras = s.loras.get(&model).cloned().unwrap_or_default();
        let blobs: Vec<String> = refs
            .iter()
            .filter_map(|r| g.media.get(r)?.blob.clone())
            .collect();
        let sent = crate::model::Sent {
            prompt: prompt.clone(),
            model: model.clone(),
            refs,
            loras: loras.iter().map(|l| l.id.clone()).collect(),
            voices: voices.len(),
            after_take: None,
            at: now_ms(),
        };
        let job = if video {
            Job::Video(VideoRequest {
                model,
                prompt,
                width: m.width,
                height: m.height,
                seconds: m.seconds.unwrap_or(5.0),
                refs: vec![],
                audio: true,
                ref_audios: vec![],
                from_video: None,
                from_frame: None,
                last_frame: false,
                seed: None,
                loras,
            })
        } else {
            Job::Image(ImageRequest {
                model,
                prompt,
                width: m.width,
                height: m.height,
                refs: vec![],
                seed: None,
                loras,
            })
        };
        (m, job, sent, blobs, voices)
    };
    let read = |ids: &[String]| -> std::result::Result<Vec<Vec<u8>>, String> {
        ids.iter()
            .map(|b| {
                e.inner
                    .story
                    .read_blob(b)
                    .map(|x| x.to_vec())
                    .map_err(|x| x.to_string())
            })
            .collect()
    };
    let (pictures, clips) = match (read(&blobs), read(&voices)) {
        (Ok(p), Ok(c)) => (p, c),
        (Err(x), _) | (_, Err(x)) => return Some(Err(x)),
    };
    let n = pictures.len();
    let job = match job {
        Job::Video(v) => Job::Video(VideoRequest {
            refs: pictures,
            ref_audios: clips,
            ..v
        }),
        Job::Image(i) => Job::Image(ImageRequest {
            refs: pictures,
            ..i
        }),
        j => j,
    };
    Some(finish_media(e, key, m, job, n, Some(sent)).await)
}

fn person(g: &Graph, o: &ObjectRev, here: bool) -> PersonView {
    PersonView {
        id: o.id.clone(),
        name: o.name.clone(),
        face: o
            .refs
            .iter()
            .map(|r| &r.media)
            .find(|m| {
                g.media
                    .get(*m)
                    .is_some_and(|m| m.status == MediaStatus::Ready)
            })
            .cloned(),
        here,
    }
}

/// What the reader sends.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Sending {
    #[serde(default)]
    pub text: String,
    /// What they do (in person).
    #[serde(default)]
    pub action: String,
    /// Their date and time in words.
    #[serde(default)]
    pub when: String,
    /// A picture or video asked for by name.
    #[serde(default)]
    pub want: Option<MediaKind>,
    /// In place of this turn of theirs (another branch; what was there stays beside it).
    #[serde(default)]
    pub instead: Option<String>,
}

impl Engine {
    fn chat_state(&self, chat: &str) -> Result<ChatState> {
        self.st()
            .graph
            .chats
            .states
            .get(chat)
            .cloned()
            .ok_or_else(|| EngineError::NotFound(chat.into()))
    }

    /// Stops what's being written. What was already on screen of it stays, cut off there
    /// (`keep`), or goes too.
    fn cut(&self, s: &mut ChatState, keep: bool) -> Result<()> {
        if s.owed.take().is_none() {
            return Ok(());
        }
        let look = {
            let mut st = self.st();
            let raw = st.chat_drafts.remove(&s.id).filter(|_| keep);
            raw.and_then(|raw| {
                // What the reader might answer comes last: by then all was said.
                let cut = !raw.contains("[Reply]");
                turn_of(&st.graph, s, &raw, false, false)
                    .map(|(t, m, _)| (ChatTurn { cut, ..t }, m))
            })
        };
        s.ask += 1;
        s.want = None;
        if let Some((turn, media)) = look {
            s.tip = Some(turn.id.clone());
            commit(self, Some(turn), media, s.clone())?;
        }
        Ok(())
    }

    /// Start a chat from the scenario as it is now.
    pub fn new_chat(&self, name: &str) -> Result<String> {
        let _one = self.inner.edits.lock().expect("edits");
        let (scenario, n) = {
            let st = self.st();
            (Scenario::of(&st.graph), st.graph.chats.starts.len() + 1)
        };
        if scenario.cast.is_empty() {
            return Err(EngineError::Invalid(
                "add someone to chat with first".into(),
            ));
        }
        let id = new_id("c");
        let at = now_ms();
        let set = &scenario.settings.chat;
        let state = ChatState {
            id: id.clone(),
            name: match name.trim() {
                "" => plain_name(n),
                x => x.into(),
            },
            live: set.photo_chat,
            owed: if set.they_start {
                Some(Owed::Reply)
            } else {
                set.photo_chat.then_some(Owed::Look)
            },
            ask: 1,
            at,
            ..Default::default()
        };
        self.write(Record::Chat(ChatStart {
            id: id.clone(),
            at,
            scenario: Box::new(scenario),
        }))?;
        diag!(event = "chat_new");
        commit(self, None, vec![], state)?;
        Ok(id)
    }

    pub fn chats(&self) -> Vec<ChatEntry> {
        let st = self.st();
        let c = &st.graph.chats;
        let mut v: Vec<ChatEntry> = c
            .states
            .values()
            .map(|s| {
                let path = c.path(s.tip.as_deref());
                let last = path
                    .iter()
                    .rev()
                    .find_map(|t| {
                        t.says
                            .iter()
                            .rev()
                            .find(|x| !x.text.is_empty())
                            .map(|x| match &x.who {
                                Some(w) => format!("{w}: {}", x.text),
                                None => x.text.clone(),
                            })
                            .or_else(|| {
                                t.sent.as_ref().map(|x| {
                                    if x.text.is_empty() {
                                        x.action.clone()
                                    } else {
                                        x.text.clone()
                                    }
                                })
                            })
                    })
                    .unwrap_or_default();
                ChatEntry {
                    id: s.id.clone(),
                    name: s.name.clone(),
                    at: s.at,
                    last: last.chars().take(160).collect(),
                    turns: path.len(),
                }
            })
            .collect();
        v.sort_by_key(|x| std::cmp::Reverse(x.at));
        v
    }

    /// A chat's last `n` turns and everything around them.
    pub fn chat_view(&self, chat: &str, n: usize) -> Result<ChatView> {
        let making = self.chat_making(chat)?;
        let st = self.st();
        let g = &st.graph;
        let c = &g.chats;
        let (Some(start), Some(s)) = (c.starts.get(chat), c.states.get(chat)) else {
            return Err(EngineError::NotFound(chat.into()));
        };
        let sc = &start.scenario;
        let path = c.path(s.tip.as_deref());
        let view = |id: &MediaId| g.media.get(id).map(view::MediaView::of);
        let turns = path[path.len().saturating_sub(n)..]
            .iter()
            .map(|t| TurnView {
                id: t.id.clone(),
                at: t.at,
                sent: t.sent.clone(),
                event: t.event.as_ref().map(|e| match e {
                    ChatEvent::Joins { who } => format!("{} joined", who.name),
                    ChatEvent::Leaves { name, .. } => format!("{name} left"),
                }),
                says: t
                    .says
                    .iter()
                    .map(|x| {
                        let m = x.media.as_ref().and_then(|m| g.media.get(m));
                        SayView {
                            who: x.who.clone(),
                            text: x.text.clone(),
                            coming: None,
                            media: m.map(view::MediaView::of),
                            gone: x.media.is_some() && m.is_none(),
                            error: m.and_then(|m| m.error.clone().or(m.made.redo_failed.clone())),
                            voice: x.voice.as_ref().and_then(view),
                        }
                    })
                    .chain(
                        t.sends
                            .iter()
                            .filter(|x| !x.who.is_empty())
                            .map(|x| SayView {
                                who: Some(x.who.clone()),
                                text: String::new(),
                                coming: Some(x.kind),
                                media: None,
                                gone: false,
                                error: None,
                                voice: None,
                            }),
                    )
                    .collect(),
                cut: t.cut,
                beside: match c.beside(t) {
                    [_] | [] => vec![],
                    v => v.to_vec(),
                },
            })
            .collect();
        let here = c.cast(chat, &path);
        let mut people: Vec<PersonView> = here.iter().map(|o| person(g, o, true)).collect();
        people.extend(
            c.everyone(chat, &path)
                .iter()
                .filter(|o| !here.iter().any(|h| h.id == o.id))
                .map(|o| person(g, o, false)),
        );
        let others = Resolver::new(g, &[], None)
            .objects()
            .into_iter()
            .filter(|o| !here.iter().any(|h| h.id == o.id))
            .map(|o| person(g, o, false))
            .collect();
        // The newest live picture asked for, while it isn't the one up.
        let next = live_turn(&path)
            .and_then(|t| view(t.live.as_ref()?))
            .filter(|m| s.live && m.status != MediaStatus::Ready);
        Ok(ChatView {
            id: s.id.clone(),
            name: s.name.clone(),
            style: sc.settings.chat.chat_style,
            voices: sc.settings.chat.chat_voices,
            you: sc.you().into(),
            people,
            others,
            turns,
            total: path.len(),
            owed: s.owed,
            describing: matches!(to_write(&st, s), Some((Work::Send | Work::Look, _))),
            remembering: s.owed.is_some() && matches!(to_write(&st, s), Some((Work::Remember, _))),
            draft: draft(&st, chat),
            suggest: match s.owed {
                Some(Owed::Reply) => vec![],
                _ => path
                    .iter()
                    .rev()
                    .take_while(|t| t.theirs())
                    .find(|t| !t.suggest.is_empty())
                    .map(|t| t.suggest.clone())
                    .unwrap_or_default(),
            },
            live_on: s.live,
            current: current(g, &path).and_then(|m| view(&m)),
            next,
            front: s
                .front
                .iter()
                .filter(|m| {
                    g.media
                        .get(*m)
                        .is_some_and(|m| m.status == MediaStatus::Requested)
                })
                .cloned()
                .collect(),
            making,
            notes: s.notes.clone(),
            can_undo: path.iter().any(|t| !t.theirs()),
            can_redo: !s.redo.is_empty(),
        })
    }

    /// How far each thing being made for a chat is.
    pub fn chat_making(&self, chat: &str) -> Result<Vec<MakingView>> {
        self.chat_state(chat)?;
        let st = self.st();
        let g = &st.graph;
        let mut v: Vec<(u64, MakingView)> = g
            .media
            .values()
            .filter(|m| to_make(m) && m.kind != MediaKind::Audio)
            .filter(|m| {
                m.beat
                    .as_ref()
                    .and_then(|b| g.chats.turns.get(b))
                    .is_some_and(|t| t.chat == chat)
            })
            .filter(|m| !unwanted(g, &m.id))
            .map(|m| {
                let job = st
                    .tasks
                    .get(&TaskKey::Media {
                        media: m.id.clone(),
                    })
                    .and_then(|t| t.job.clone());
                let running = job.as_ref().is_some_and(|j| self.inner.backend.started(j));
                (
                    m.at,
                    MakingView {
                        media: m.id.clone(),
                        running,
                        loading: job.as_ref().is_some_and(|j| self.inner.backend.loading(j)),
                        progress: job.and_then(|j| self.inner.backend.progress(&j)),
                    },
                )
            })
            .collect();
        v.sort_by_key(|x| x.0);
        Ok(v.into_iter().map(|x| x.1).collect())
    }

    /// Send something. Whatever is being written stops where it is, and is answered to.
    pub fn chat_send(&self, chat: &str, x: Sending) -> Result<()> {
        let sent = crate::chat::Sent {
            action: x.action.trim().chars().take(4000).collect(),
            text: x.text.trim().chars().take(8000).collect(),
            when: x.when.trim().chars().take(80).collect(),
        };
        if sent.action.is_empty() && sent.text.is_empty() {
            return Err(EngineError::Invalid("write something first".into()));
        }
        let _one = self.inner.edits.lock().expect("edits");
        let mut s = self.chat_state(chat)?;
        self.cut(&mut s, x.instead.is_none())?;
        if let Some(i) = &x.instead {
            let st = self.st();
            let t = st
                .graph
                .chats
                .turns
                .get(i)
                .filter(|t| t.chat == chat && t.sent.is_some())
                .ok_or_else(|| EngineError::NotFound(i.clone()))?;
            s.tip = t.parent.clone();
        }
        let turn = ChatTurn {
            id: new_id("t"),
            chat: chat.into(),
            parent: s.tip.clone(),
            at: now_ms(),
            sent: Some(sent),
            ..Default::default()
        };
        s.tip = Some(turn.id.clone());
        s.want = x
            .want
            .filter(|k| matches!(k, MediaKind::Image | MediaKind::Video));
        self.ask(&mut s, Owed::Reply);
        commit(self, Some(turn), vec![], s)
    }

    fn ask(&self, s: &mut ChatState, owed: Owed) {
        s.owed = Some(owed);
        s.ask += 1;
        s.front.clear();
        s.redo.clear();
        s.at = now_ms();
    }

    /// Stop what's being written (what's on screen of it stays).
    pub fn chat_stop(&self, chat: &str) -> Result<()> {
        let _one = self.inner.edits.lock().expect("edits");
        let mut s = self.chat_state(chat)?;
        self.cut(&mut s, true)?;
        commit(self, None, vec![], s)
    }

    /// Let them go on without the reader.
    pub fn chat_go_on(&self, chat: &str) -> Result<()> {
        let _one = self.inner.edits.lock().expect("edits");
        let mut s = self.chat_state(chat)?;
        if s.owed == Some(Owed::Reply) {
            return Ok(());
        }
        self.cut(&mut s, false)?;
        self.ask(&mut s, Owed::Reply);
        commit(self, None, vec![], s)
    }

    /// The last reply again, another way (the one before stays beside it).
    pub fn chat_retry(&self, chat: &str) -> Result<()> {
        let _one = self.inner.edits.lock().expect("edits");
        let mut s = self.chat_state(chat)?;
        self.cut(&mut s, false)?;
        {
            let st = self.st();
            let path = st.graph.chats.path(s.tip.as_deref());
            if let Some(t) = path
                .iter()
                .rev()
                .take_while(|t| t.theirs())
                .find(|t| !t.says.is_empty())
            {
                s.tip = t.parent.clone();
            }
        }
        self.ask(&mut s, Owed::Reply);
        commit(self, None, vec![], s)
    }

    /// Take back the last thing the reader did and all that came of it. Gives back what
    /// they had written.
    pub fn chat_undo(&self, chat: &str) -> Result<Option<crate::chat::Sent>> {
        let _one = self.inner.edits.lock().expect("edits");
        let mut s = self.chat_state(chat)?;
        self.cut(&mut s, false)?;
        let undone = {
            let st = self.st();
            st.graph
                .chats
                .path(s.tip.as_deref())
                .into_iter()
                .rev()
                .find(|t| !t.theirs())
                .cloned()
        };
        let back = undone.and_then(|t| {
            s.redo.extend(s.tip.take());
            s.tip = t.parent;
            t.sent
        });
        s.front.clear();
        commit(self, None, vec![], s)?;
        Ok(back)
    }

    pub fn chat_redo(&self, chat: &str) -> Result<()> {
        let _one = self.inner.edits.lock().expect("edits");
        let mut s = self.chat_state(chat)?;
        self.cut(&mut s, false)?;
        if let Some(t) = s.redo.pop() {
            s.tip = Some(t);
        }
        commit(self, None, vec![], s)
    }

    /// To the line of turns through this one (beside the one on screen).
    pub fn chat_go_to(&self, chat: &str, turn: &str) -> Result<()> {
        let _one = self.inner.edits.lock().expect("edits");
        let mut s = self.chat_state(chat)?;
        self.cut(&mut s, true)?;
        {
            let st = self.st();
            let c = &st.graph.chats;
            if c.turns.get(turn).is_none_or(|t| t.chat != chat) {
                return Err(EngineError::NotFound(turn.into()));
            }
            s.tip = Some(c.end_of(turn));
        }
        s.redo.clear();
        s.front.clear();
        commit(self, None, vec![], s)
    }

    /// The live picture on or off.
    pub fn chat_live(&self, chat: &str, on: bool) -> Result<()> {
        let _one = self.inner.edits.lock().expect("edits");
        let mut s = self.chat_state(chat)?;
        s.live = on;
        let pictured = {
            let st = self.st();
            let path = st.graph.chats.path(s.tip.as_deref());
            path.iter().any(|t| t.live.is_some())
        };
        match s.owed {
            None if on && !pictured => {
                s.owed = Some(Owed::Look);
                s.ask += 1;
            }
            // (One asked for by hand still comes.)
            Some(Owed::Look) if !on && s.want.is_none() => {
                s.owed = None;
                s.ask += 1;
            }
            _ => {}
        }
        commit(self, None, vec![], s)
    }

    /// A picture or video of how things are now, asked of nobody: a picture is the new
    /// live one (with that off, one of its own, as a video is).
    pub fn chat_look(&self, chat: &str, video: bool) -> Result<()> {
        let _one = self.inner.edits.lock().expect("edits");
        let mut s = self.chat_state(chat)?;
        if s.owed.is_some() {
            return Err(EngineError::Invalid(
                "something is still being written: try again when it's done".into(),
            ));
        }
        s.want = if video {
            Some(MediaKind::Video)
        } else {
            (!s.live).then_some(MediaKind::Image)
        };
        s.owed = Some(Owed::Look);
        s.ask += 1;
        commit(self, None, vec![], s)
    }

    /// Someone types a message here, on one more screen or (`on` false) on one fewer.
    pub fn chat_typing(&self, chat: &str, on: bool) {
        {
            let mut st = self.st();
            let n = st.typing.entry(chat.into()).or_default();
            *n = if on { *n + 1 } else { n.saturating_sub(1) };
            if *n == 0 {
                st.typing.remove(chat);
            }
        }
        self.wake();
    }

    /// What the reader was waiting on goes on in the background.
    pub fn chat_background(&self, chat: &str) -> Result<()> {
        let _one = self.inner.edits.lock().expect("edits");
        let mut s = self.chat_state(chat)?;
        s.front.clear();
        commit(self, None, vec![], s)
    }

    /// Tell one of them something alone, from now on.
    pub fn chat_note(&self, chat: &str, who: &str, text: &str) -> Result<()> {
        let text: String = text.trim().chars().take(2000).collect();
        if text.is_empty() {
            return Err(EngineError::Invalid("write what to tell them".into()));
        }
        let _one = self.inner.edits.lock().expect("edits");
        let mut s = self.chat_state(chat)?;
        s.notes.push(PrivateNote {
            id: new_id("n"),
            who: who.into(),
            text,
            at: now_ms(),
        });
        commit(self, None, vec![], s)
    }

    pub fn chat_unnote(&self, chat: &str, note: &str) -> Result<()> {
        let _one = self.inner.edits.lock().expect("edits");
        let mut s = self.chat_state(chat)?;
        s.notes.retain(|n| n.id != note);
        commit(self, None, vec![], s)
    }

    /// Someone of the scenario (as they are in it now) comes in, or someone leaves.
    pub fn chat_person(&self, chat: &str, who: &str, comes: bool) -> Result<()> {
        let _one = self.inner.edits.lock().expect("edits");
        let mut s = self.chat_state(chat)?;
        self.cut(&mut s, true)?;
        let event = {
            let st = self.st();
            let g = &st.graph;
            let here = g.chats.cast(chat, &g.chats.path(s.tip.as_deref()));
            let found = here.iter().find(|o| o.id == who);
            if comes {
                if found.is_some() {
                    return Err(EngineError::Invalid("they're here already".into()));
                }
                let o = Resolver::new(g, &[], None)
                    .objects()
                    .into_iter()
                    .find(|o| o.id == who)
                    .cloned()
                    .ok_or_else(|| EngineError::NotFound(who.into()))?;
                ChatEvent::Joins { who: Box::new(o) }
            } else {
                let o = found.ok_or_else(|| EngineError::NotFound(who.into()))?;
                if here.len() == 1 {
                    return Err(EngineError::Invalid(
                        "nobody would be left to chat with".into(),
                    ));
                }
                ChatEvent::Leaves {
                    who: o.id.clone(),
                    name: o.name.clone(),
                }
            }
        };
        let turn = ChatTurn {
            id: new_id("t"),
            chat: chat.into(),
            parent: s.tip.clone(),
            at: now_ms(),
            event: Some(event),
            ..Default::default()
        };
        s.tip = Some(turn.id.clone());
        s.redo.clear();
        commit(self, Some(turn), vec![], s)
    }

    pub fn chat_rename(&self, chat: &str, name: &str) -> Result<()> {
        let _one = self.inner.edits.lock().expect("edits");
        let mut s = self.chat_state(chat)?;
        let name: String = name.trim().chars().take(120).collect();
        if !name.is_empty() {
            s.name = name;
        }
        commit(self, None, vec![], s)
    }

    /// Bring a chat up to its scenario as it is now: models, settings, situation, and
    /// those in it as they are now. Nobody comes or goes by it.
    pub fn chat_update(&self, chat: &str) -> Result<()> {
        let _one = self.inner.edits.lock().expect("edits");
        self.chat_state(chat)?;
        let start = {
            let st = self.st();
            let g = &st.graph;
            let mut c = g.chats.starts[chat].clone();
            let now = Scenario::of(g);
            for o in &mut c.scenario.cast {
                if let Some(n) = now.cast.iter().find(|n| n.id == o.id) {
                    *o = n.clone();
                }
            }
            c.scenario.settings = now.settings;
            c.scenario.prompts = now.prompts;
            c
        };
        self.write(Record::Chat(start))?;
        self.emit(Event::Chat { chat: chat.into() });
        self.wake();
        Ok(())
    }

    /// Delete a chat for good, with every picture and video in it.
    pub fn chat_delete(&self, chat: &str) -> Result<()> {
        let _one = self.inner.edits.lock().expect("edits");
        self.chat_state(chat)?;
        let ids: Vec<MediaId> = {
            let mut st = self.st();
            st.chat_drafts.remove(chat);
            st.graph
                .chats
                .turns
                .values()
                .filter(|t| t.chat == chat)
                .flat_map(|t| t.media().cloned())
                .collect()
        };
        self.write(Record::ChatGone { id: chat.into() })?;
        self.drop_media(&ids)?;
        diag!(event = "chat_gone");
        self.emit(Event::Chat { chat: chat.into() });
        self.wake();
        Ok(())
    }

    /// Delete pictures and videos of chats for good (their place in the chat says so).
    pub fn chat_delete_media(&self, chat: &str, ids: &[MediaId]) -> Result<usize> {
        let _one = self.inner.edits.lock().expect("edits");
        self.chat_state(chat)?;
        let ids: Vec<MediaId> = {
            let st = self.st();
            let c = &st.graph.chats;
            ids.iter()
                .filter(|id| {
                    st.graph
                        .media
                        .get(*id)
                        .and_then(|m| c.turns.get(m.beat.as_ref()?))
                        .is_some_and(|t| t.chat == chat)
                })
                .cloned()
                .collect()
        };
        self.drop_media(&ids)?;
        self.emit(Event::Chat { chat: chat.into() });
        self.wake();
        Ok(ids.len())
    }

    /// Media gone for good: its files, and every mention of it in the log.
    fn drop_media(&self, ids: &[MediaId]) -> Result<()> {
        let blobs: Vec<String> = {
            let st = self.st();
            ids.iter()
                .filter_map(|id| st.graph.media.get(id))
                .flat_map(|m| {
                    m.blob
                        .iter()
                        .chain(&m.last_frame)
                        .chain(m.made.earlier.iter().map(|t| &t.blob))
                        .cloned()
                        .collect::<Vec<_>>()
                })
                .collect()
        };
        self.write(Record::MediaGone { ids: ids.to_vec() })?;
        self.compact()?;
        for b in blobs {
            // (A file that won't go now is only an unreadable leftover.)
            let _ = self.inner.story.delete_blob(&b);
        }
        Ok(())
    }

    /// Every picture and video of a chat, newest first.
    pub fn chat_album(&self, chat: &str) -> Result<Vec<AlbumEntry>> {
        self.chat_state(chat)?;
        let st = self.st();
        let g = &st.graph;
        let on: HashSet<&str> = g.chats.on(chat).iter().map(|t| t.id.as_str()).collect();
        let mut v = Vec::new();
        for t in g.chats.turns.values().filter(|t| t.chat == chat) {
            let mut add = |id: &MediaId, kind: &str, who: Option<String>| {
                if let Some(m) = g.media.get(id) {
                    v.push(AlbumEntry {
                        media: view::MediaView::of(m),
                        kind: kind.into(),
                        at: m.at,
                        turn: t.id.clone(),
                        who,
                        on: on.contains(t.id.as_str()),
                    });
                }
            };
            for x in &t.says {
                if let Some(id) = &x.media {
                    let video = g.media.get(id).is_some_and(|m| m.kind == MediaKind::Video);
                    add(id, if video { "video" } else { "picture" }, x.who.clone());
                }
            }
            if let Some(id) = t.live_alone() {
                add(id, "live", None);
            }
            // Looks once they're made (till then nobody knows of them).
            for l in &t.looks {
                if g.media
                    .get(&l.media)
                    .is_some_and(|m| m.status == MediaStatus::Ready)
                {
                    add(&l.media, "live", None);
                }
            }
        }
        v.sort_by(|a, b| (b.at, &b.media.id).cmp(&(a.at, &a.media.id)));
        Ok(v)
    }

    /// Messages on a chat's screen with these words in them, newest first.
    pub fn chat_search(&self, chat: &str, words: &str) -> Result<Vec<Found>> {
        self.chat_state(chat)?;
        let w = words.trim().to_lowercase();
        if w.is_empty() {
            return Ok(vec![]);
        }
        let st = self.st();
        let c = &st.graph.chats;
        let you = c.starts[chat].scenario.you();
        let mut v = Vec::new();
        for t in c.on(chat).into_iter().rev() {
            let mut add = |who: &str, text: &str| {
                if text.to_lowercase().contains(&w) {
                    v.push(Found {
                        turn: t.id.clone(),
                        who: who.into(),
                        text: text.into(),
                        at: t.at,
                    });
                }
            };
            for x in t.says.iter().rev() {
                add(x.who.as_deref().unwrap_or(""), &x.text);
            }
            if let Some(s) = &t.sent {
                add(you, &s.text);
                add(you, &s.action);
            }
        }
        Ok(v)
    }

    /// Pictures or videos asked for are still to be made (they're finished with nobody
    /// there; each is given up on after a few tries, so this ends).
    pub fn chats_busy(&self) -> bool {
        let st = self.st();
        st.graph.kind() == Kind::Chat
            && !st.held
            && !st.paused
            && wants(&st).iter().any(|w| match w.key {
                TaskKey::Media { .. } => w.priority >= BACKGROUND,
                // Still to be put in words, then made.
                TaskKey::Chat { what, .. } => what == Work::Send,
                _ => false,
            })
    }
}
