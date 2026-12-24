//! Building what the LLM sees for one generation, and answering its tool calls.
//!
//! Ordered for KV-cache prefix reuse: the system message (engine prompt, story prompts,
//! objects) changes rarely; the user message (summaries, state, pictures, recent beats)
//! changes every beat.

use std::collections::{HashMap, HashSet};
use std::fmt::Write;

use serde_json::{Value, json};

use crate::backend::Message;
use crate::contract::ENGINE_PROMPT;
use crate::model::{
    DEFAULT_MEDIA_GUIDE, Graph, Hop, MEDIA_PROMPT, MediaStatus, Next, PICTURE_PROMPT, Resolver,
    STEER_PROMPT, STORY_PROMPT, STYLE_PROMPT, Scope,
};
use crate::model::{Show, scene_start, sheet_dated};

pub struct Limits {
    pub recent_beats: usize,
    pub summaries: usize,
    pub pictures: usize,
    /// Pictures and earlier lines the engine looks up for each beat.
    pub lookups: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            recent_beats: 12,
            summaries: 6,
            pictures: 24,
            lookups: 4,
        }
    }
}

fn line_text(speaker: &Option<String>, text: &str) -> String {
    match speaker {
        Some(s) => format!("{s}: {text}"),
        None => text.to_string(),
    }
}

fn choice_label(graph: &Graph, hop: &Hop) -> Option<String> {
    let b = graph.beats.get(&hop.beat)?;
    match (&b.next, hop.exit) {
        // A choice the player wrote themselves: said so, so the story takes it as a free
        // action (and what else they wrote) rather than one of its own options.
        // An earlier pick matters now: which one this way is for.
        (Next::Depends { ways, .. }, Some(e)) => ways
            .get(e)
            .map(|w| format!("{w} [back then: now it matters]")),
        (Next::Choices { choices, .. }, Some(e)) => choices.get(e).map(|c| {
            if c.own {
                format!(
                    "{} [the player wrote this themselves, not one of your options: act on it as best fits the story]",
                    c.label
                )
            } else {
                c.label.clone()
            }
        }),
        _ => None,
    }
}

/// What was taken at `seen[i]`, to go on from there: the player's pick, or, where its way
/// is left out (`seen` is a [`crate::model::road`]), that there was one.
fn went_on(graph: &Graph, seen: &[Hop], i: usize, parent: &[Hop]) -> Option<String> {
    let h = &seen[i];
    let label = choice_label(graph, h)?;
    let next = seen.get(i + 1).map(|n| &n.beat);
    let apart = match next {
        Some(n) => !graph
            .versions(&h.beat, h.exit.unwrap_or(0))
            .iter()
            .any(|v| v == n),
        None => parent.last().is_some_and(|l| l.beat != h.beat),
    };
    Some(match apart {
        true => "(Each player picked one, read what came of it, and their ways met again.)".into(),
        false => format!("(The player chose: {label})"),
    })
}

/// Messages for generating the beat after `parent` (or, with `target`, regenerating that
/// existing beat, which sits after `parent`).
pub fn messages(graph: &Graph, parent: &[Hop], target: Option<&str>, lim: &Limits) -> Vec<Message> {
    let (sys, user) = parts(graph, parent, target, lim);
    vec![Message::new("system", sys), Message::new("user", user)]
}

/// A beat's generation as a chat, for backends that keep a conversation's processed
/// state (KV cache sessions).
///
/// The story is cut into segments. A segment's first turn carries the full context
/// (summaries, notes, pictures, recent beats); each later beat adds a short turn (the
/// choice taken, new pictures, the state sheet) and its reply. A segment ends where the
/// system prompt changes (a revision anchored on the path) or after `segment` beats, so
/// the conversation stays short. Every turn and reply is stored on its beat, so the chat
/// is always rebuildable without the backend's cache.
pub struct Chat {
    pub system: String,
    /// Hash of `system` (stored on the new beat).
    pub sys: u64,
    /// Earlier beats of this segment: (beat, user turn, reply). An empty beat: a turn that
    /// wasn't a beat (the bigger story, before the beat after it).
    pub history: Vec<(String, String, String)>,
    /// The turn that asks for this beat.
    pub user: String,
}

impl Chat {
    /// Starts a new segment (the turn carries the full context).
    pub fn seg_start(&self) -> bool {
        self.history.is_empty()
    }

    /// The whole conversation.
    pub fn messages(&self) -> Vec<Message> {
        let mut m = vec![Message::new("system", self.system.clone())];
        for (_, u, a) in &self.history {
            m.push(Message::new("user", u.clone()));
            m.push(Message::new("assistant", a.clone()));
        }
        m.push(Message::new("user", self.user.clone()));
        m
    }
}

pub fn hash_text(s: &str) -> u64 {
    // FNV-1a: stable across runs and builds (stored on beats).
    s.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
        (h ^ b as u64).wrapping_mul(0x0100_0000_01b3)
    })
}

pub fn chat(
    graph: &Graph,
    parent: &[Hop],
    target: Option<&str>,
    lim: &Limits,
    segment: usize,
) -> Chat {
    let (system, full) = parts(graph, parent, target, lim);
    let sys = hash_text(&system);
    // Walk back through this segment: same system prompt, turns recorded, until its start.
    let mut history = Vec::new();
    let mut beats = 0;
    let mut complete = false;
    let seen = crate::model::road(graph, parent);
    for h in seen.iter().rev() {
        let Some(b) = graph.beats.get(&h.beat) else {
            break;
        };
        let (Some(turn), Some(reply)) = (&b.turn, &b.reply) else {
            break;
        };
        if b.sys != sys {
            break;
        }
        history.push((b.id.clone(), turn.clone(), reply.clone()));
        // The bigger story, written just before it in the same conversation.
        if let Some((ask, notes)) = &b.arc_chat {
            history.push((String::new(), ask.clone(), notes.clone()));
        }
        beats += 1;
        if b.seg_start {
            complete = true;
            break;
        }
    }
    history.reverse();
    if !complete || beats >= segment {
        return Chat {
            system,
            sys,
            history: vec![],
            user: full,
        };
    }
    let user = turn(graph, parent, target, lim, &history);
    Chat {
        system,
        sys,
        history,
        user,
    }
}

/// Who and what is here, lowercase: in the scene's plan, named or speaking in the last
/// beat, or in the picture on screen.
fn here(graph: &Graph, parent: &[Hop]) -> String {
    let mut said = String::new();
    if let Some(last) = parent.last().and_then(|h| graph.beats.get(&h.beat)) {
        for l in &last.lines {
            let _ = write!(said, "{} {} ", l.speaker.as_deref().unwrap_or(""), l.text);
        }
    }
    if let Some(p) = scene_start(graph, parent)
        .and_then(|i| graph.beats.get(&parent[i].beat))
        .and_then(|b| b.scene.as_ref())
    {
        said.push_str(&p.who.join(" "));
    }
    if let Some(on) = crate::model::showing_at(graph, parent) {
        said.push(' ');
        said.push_str(&on.objects.join(" "));
    }
    said.to_lowercase()
}

/// The state sheet (see [`crate::model::Sheet`]) with each one's setup description: who
/// and what is here first, then (with `all`) everyone else. Near where the next beat is
/// written: a small model forgets a description far up the system prompt (a one-eyed
/// robot got "a pair of glowing blue eyes"; 2026-11-23), and looks drifted from beat to
/// beat with nothing to hold them (2026-12-01 alpha).
fn sheet_section(u: &mut String, graph: &Graph, parent: &[Hop], all: bool) {
    let sheet = sheet_dated(graph, parent);
    let said: HashSet<String> = crate::model::name_words(&here(graph, parent))
        .into_iter()
        .collect();
    let mentioned = |n: &str| crate::model::name_words(n).iter().any(|w| said.contains(w));
    let res = Resolver::new(graph, parent, None);
    let objects = res.objects();
    let mut rows: Vec<(bool, String)> = vec![];
    let mut done: Vec<String> = vec![];
    for o in &objects {
        let n = o.name.trim();
        if n.is_empty() {
            continue;
        }
        let entry = sheet
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(n) || crate::model::same_name(k, n));
        let is_here = mentioned(n);
        if let Some((k, _)) = entry {
            done.push(k.clone());
        }
        if !is_here && (!all || entry.is_none()) {
            continue;
        }
        let mut row = format!("- {n}");
        if is_here && !o.description.trim().is_empty() {
            let d: String = o.description.trim().chars().take(300).collect();
            let _ = write!(row, " (setup: {d})");
        }
        if let Some((_, a)) = entry {
            let _ = write!(row, " now: {}", attrs(a));
        }
        rows.push((is_here, row));
    }
    for (k, a) in &sheet {
        if done.contains(k) {
            continue;
        }
        let is_here = mentioned(k) || k == "player" || k == "story";
        if all || is_here {
            rows.push((is_here, format!("- {k}: {}", attrs(a))));
        }
    }
    if rows.is_empty() {
        return;
    }
    // Here first, then the rest; bounded.
    rows.sort_by_key(|r| !r.0);
    rows.truncate(16);
    u.push_str("# STATE SHEET (how they are now, as last written; [from scene ...] marks what was last written in an earlier scene and may no longer hold)\n");
    for (_, r) in rows {
        u.push_str(&r);
        u.push('\n');
    }
    u.push('\n');
}

fn attrs(a: &std::collections::BTreeMap<String, String>) -> String {
    a.iter()
        .map(|(k, v)| format!("{k}: {v}"))
        .collect::<Vec<_>>()
        .join("; ")
}

/// The scene the next beat is in: its plan and how far it has gone, or that the beat
/// opens a new one.
pub fn scene_now(graph: &Graph, parent: &[Hop]) -> String {
    scene_here(graph, parent) + &ways_section(graph, parent)
}

/// Most earlier picks listed to the storyteller (the latest; only against a prompt that
/// grows with the story).
const PICKS: usize = 24;

/// The earlier choices whose pick may decide how the beat after `parent` goes on: every
/// one who comes this way made one of them. Only from the road all share, on a pick the
/// story has moved on from (another decision has come since), and once a scene for each
/// (left open, every beat looked back on the choice just made, 2026-12-22).
pub fn earlier_picks(graph: &Graph, parent: &[Hop]) -> Vec<crate::model::Fork> {
    let (open, mut met) = crate::model::forks(graph, parent);
    // Nor on the beat where ways have just met: what it was asked for there was the choice
    // just made, all over again.
    let meets = parent
        .last()
        .and_then(|h| graph.beats.get(&h.beat))
        .is_some_and(|b| b.back.is_some());
    if !open.is_empty() || meets {
        return vec![];
    }
    met.pop();
    let scene = crate::model::scene_start(graph, parent).unwrap_or(0);
    let used: Vec<&str> = parent[scene.min(parent.len())..]
        .iter()
        .filter_map(|h| match &graph.beats.get(&h.beat)?.next {
            Next::Depends { on, .. } => Some(on.as_str()),
            _ => None,
        })
        .collect();
    met.retain(|f| !used.contains(&f.beat.as_str()));
    met.split_off(met.len().saturating_sub(PICKS))
}

/// Where the next beat is on the road: on a way out of a choice, where its ways meet, and
/// what players picked before (it is read by all of them).
fn ways_section(graph: &Graph, parent: &[Hop]) -> String {
    let mut out = String::new();
    let labels = |beat: &str| -> Vec<String> {
        match graph.beats.get(beat).map(|b| &b.next) {
            Some(Next::Choices { choices, .. }) => {
                choices.iter().map(|c| c.label.trim().to_string()).collect()
            }
            Some(Next::Depends { ways, .. }) => ways.clone(),
            _ => vec![],
        }
    };
    // Each option with what came of it, as planned when it was offered.
    let options = |beat: &str| -> Vec<String> {
        let ways: Vec<String> = match graph.beats.get(beat).map(|b| &b.next) {
            Some(Next::Choices { choices, .. }) => choices
                .iter()
                .map(|c| c.way.clone().unwrap_or_default())
                .collect(),
            Some(Next::Depends { so, .. }) => so.clone(),
            _ => vec![],
        };
        labels(beat)
            .iter()
            .enumerate()
            .map(|(i, l)| match ways.get(i).map(|w| w.trim()) {
                Some(w) if !w.is_empty() => format!("\"{l}\": {w}"),
                _ => format!("\"{l}\""),
            })
            .collect()
    };
    let (open, shared) = crate::model::forks(graph, parent);
    let last = parent.last().and_then(|h| graph.beats.get(&h.beat));
    let met = earlier_picks(graph, parent);
    if let Some(f) = last.and_then(|b| b.back.as_ref()) {
        let meets = match graph.beats.get(f).map(|b| &b.next) {
            Some(Next::Choices { meets, .. }) => meets.clone().unwrap_or_default(),
            Some(Next::Depends { meets, .. }) => meets.clone(),
            _ => String::new(),
        };
        out.push_str("# THE WAYS MEET HERE\nEach player has just read the short way of their own pick (you don't see them here):\n");
        for o in options(f) {
            let _ = writeln!(out, "- {o}");
        }
        let _ = writeln!(
            out,
            "Now everyone reads the same again. What happens next: {}\nOpen on that, already happening, a little later than the choice: the moment of the choice, its gestures and its talk are used up. It follows from every one of these ways: mention nothing that only one of them brought, and never that it could have gone another way.",
            meets.trim()
        );
    }
    // The beats after: the writer never saw the ways, and did over again what one had.
    if open.is_empty()
        && last.is_some_and(|b| b.back.is_none())
        && let Some(f) = shared.last()
    {
        out.push_str("# USED UP (each of these happened to some players only, on the way of their pick: don't do it again, and don't tell it as known to all)\n");
        for o in options(&f.beat) {
            let _ = writeln!(out, "- {o}");
        }
    }
    if let Some(f) = open.last() {
        let mine = labels(&f.beat).get(f.exit).cloned().unwrap_or_default();
        let brings = match f.way.is_empty() {
            true => String::new(),
            false => format!(" What it was to bring: {}", f.way),
        };
        // An earlier pick matters now: what happened then, for these players only.
        let mut back_then = String::new();
        if let Some(Next::Depends { on, .. }) = graph.beats.get(&f.beat).map(|b| &b.next)
            && last.is_some_and(|b| b.id == f.beat)
        {
            back_then.push_str("# BACK THEN (what these players read after that pick)\n");
            for h in crate::model::way_taken(graph, parent, on) {
                for l in graph.beats.get(&h.beat).iter().flat_map(|b| &b.lines) {
                    let _ = writeln!(back_then, "{}", line_text(&l.speaker, &l.text));
                }
            }
        }
        let _ = writeln!(
            out,
            "{back_then}# A WAY OF ITS OWN\nThis is only for those who picked \"{mine}\".{brings}\nPlay it out, with what stays changed in the state sheet. If it has happened by the end of this beat, end with \"back\". Everyone then goes on to this, so never write it yourself: {}",
            f.meets
        );
    }
    if !met.is_empty() {
        out.push_str("# WHAT PLAYERS PICKED BEFORE\nAll of them read what comes now, so don't tell as fact what only one pick brought. These can come back (\"depends\"): each pick then gets its own next beats, with something different happening in them.\n");
        for f in &met {
            let _ = writeln!(out, "- {}: {}", f.beat, options(&f.beat).join(" / "));
        }
    }
    out
}

fn scene_here(graph: &Graph, parent: &[Hop]) -> String {
    if scene_opens(graph, parent) {
        return "This beat opens a new scene: write its plan (\"scene\"). \"point\" is what goes wrong or changes for someone in it, never atmosphere or an arrival. Open on it as it is already happening: the first line is something someone does or says, or the odd, exact thing the player notices; not the weather, the light or the mood.\n".into();
    }
    let Some(i) = scene_start(graph, parent) else {
        return String::new();
    };
    let Some(b) = graph.beats.get(&parent[i].beat) else {
        return String::new();
    };
    let k = parent.len() - i + 1;
    let mut out = match &b.scene {
        Some(p) => format!(
            "# THIS SCENE (the next beat is its beat {k}): {}. Where: {}. Who: {}. Point: {}. Ends: {}\n",
            p.title.trim(),
            p.place.trim(),
            p.who.join(", "),
            p.point.trim(),
            p.ends.trim()
        ),
        None => format!(
            "# THIS SCENE (the next beat is its beat {k}): {}\n",
            b.label.as_deref().unwrap_or("").trim()
        ),
    };
    out.push_str(&goes_on_section(graph, parent));
    out
}

/// Does the beat after `parent` open a scene: the first beat, or the one after a scene
/// ended.
pub fn scene_opens(graph: &Graph, parent: &[Hop]) -> bool {
    parent
        .last()
        .is_none_or(|h| graph.beats.get(&h.beat).is_some_and(|b| b.ends_scene))
}

/// The next scenes other ways through the scene `through` is in already went on to
/// (inside the same story: the same lasting choices, from before the storyteller picked
/// at each scene's end), oldest first: the storyteller ending it may go on to one.
pub fn next_scenes(graph: &Graph, through: &[Hop], me: &str) -> Vec<crate::model::BeatId> {
    let Some(i) = scene_start(graph, through) else {
        return vec![];
    };
    let start = &through[i].beat;
    let story = story_of(graph, through);
    let on_path: HashSet<&str> = through.iter().map(|h| h.beat.as_str()).collect();
    graph
        .beats
        .values()
        .filter(|b| b.ends_scene && b.id != me)
        .filter(|b| {
            crate::model::origin_path(graph, &b.id).is_some_and(|o| {
                scene_start(graph, &o).is_some_and(|i| &o[i].beat == start)
                    && story_of(graph, &o[..o.len() - 1]) == story
            })
        })
        .filter_map(|b| graph.follow(&b.id, 0, None))
        .filter(|n| (n.scene.is_some() || n.label.is_some()) && !on_path.contains(n.id.as_str()))
        .map(|n| (n.at, n.id.clone()))
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .map(|(_, id)| id)
        .fold(vec![], |mut v, id| {
            if !v.contains(&id) {
                v.push(id);
            }
            v
        })
}

/// For the storyteller about to end a scene: the next scenes other ways through it went
/// on to, to go on to one or not.
pub fn goes_on_section(graph: &Graph, parent: &[Hop]) -> String {
    if scene_opens(graph, parent) {
        return String::new();
    }
    let to = next_scenes(graph, parent, "");
    if to.is_empty() {
        return String::new();
    }
    let mut out = String::from(
        "# OTHER WAYS THROUGH THIS SCENE WENT ON TO (when you end it, \"goes_on\" picks one of these that fits what happened on this way too, or \"new\")\n",
    );
    for id in to {
        if let Some(b) = graph.beats.get(&id) {
            let _ = match &b.scene {
                Some(p) => writeln!(
                    out,
                    "- {id}: {}. Where: {}. Who: {}. Point: {}",
                    p.title.trim(),
                    p.place.trim(),
                    p.who.join(", "),
                    p.point.trim()
                ),
                None => writeln!(out, "- {id}: {}", b.label.as_deref().unwrap_or("").trim()),
            };
        }
    }
    out
}

/// The bigger story is written (again) before the beat after `parent`: a scene opens, or
/// the reader wanted more after an ending.
pub fn arc_due(graph: &Graph, parent: &[Hop]) -> bool {
    scene_opens(graph, parent)
        || parent
            .last()
            .and_then(|h| graph.beats.get(&h.beat))
            .is_some_and(|b| b.kept_going)
}

/// The bigger story as last written on the path.
pub fn arc_at<'a>(graph: &'a Graph, parent: &[Hop]) -> Option<&'a str> {
    parent
        .iter()
        .rev()
        .find_map(|h| graph.beats.get(&h.beat)?.arc.as_deref())
}

/// How the bigger story is used.
const ARC_RULE: &str = "The player hasn't read them. Never tell them outright; let what happens, what people say and what they avoid lead there, piece by piece. What the player does, and the author's directions, come before them. The notes say \"the player\"; the story's lines say \"you\" (unless the author wants it otherwise), and when they speak, \"speaker\" is their name.";

/// The bigger story as given with a beat's turn.
pub fn arc_section(arc: &str) -> String {
    format!(
        "# THE BIGGER STORY (your own notes. {ARC_RULE})\n{}\n\n",
        arc.trim()
    )
}

/// The turn before a scene opens: the next beat's own turn (`user`: all it goes on), asked
/// for the bigger story instead.
pub fn arc_turn(graph: &Graph, parent: &[Hop], user: &str) -> String {
    let mut u = user.trim_end().to_string();
    // It ends by asking for the beat: that comes after.
    for end in [
        "Begin the story with its opening beat.",
        NEXT_BEAT.trim_end(),
    ] {
        if let Some(t) = u.strip_suffix(end) {
            u = t.trim_end().to_string();
        }
    }
    u.push_str("\n\n");
    match arc_at(graph, parent) {
        None => u.push_str(
            "Don't write a beat yet. First work out the bigger story, in private notes to yourself that the player never sees. Start with one line, \"Not this:\", naming the version everyone would write (its secret, its villain, its opening), and then write a different one: more personal and harder to guess, that these people in this place would really do. Stay in the author's world, genre and tone (a grounded story has a down-to-earth answer: people, money, love, fear, an accident). Settle it in definite facts (names, what happened, when, why), not possibilities:\n\
- What is really going on: what happened before the story opens, what each one wants, what they hide and from whom. Everyone has a reason that makes sense to them.\n\
- What the player is up against, what it will cost, and the question that keeps them reading until the end.\n\
- The few big turns between here and the ending, each changing what the player thinks they know, and what pushes things on if the player does nothing.\n\
- What to plant early that pays off later (an object, a remark, a habit), and where.\n\
- The road every player travels: the turns that come whatever they pick, and which picks along it would be remembered, by whom, and when that comes back.\n\
- Two or three quite different ways it could end, depending on what the player does.\n",
        ),
        Some(a) => {
            let _ = write!(
                u,
                "Don't write a beat yet. First look at the whole story again. Your private notes on it so far (the player never sees them):\n{}\n\nWrite them again as they stand now, whole. Facts the player has already come across stay as they are; the rest may change if what the player did makes something better possible. Say:\n\
- What is really going on, and what each one wants and hides now.\n\
- What the player knows, what they wrongly believe, and what their choices have already changed: those must matter from here on.\n\
- What is planted and not yet paid off.\n\
- The turns still to come and the endings still open; how near the end is.\n",
                a.trim()
            );
        }
    }
    u.push_str("Then \"scene\", the scene that comes now: what is already happening, and going wrong for someone, when the player walks into it (and how what the player did brought it on); what each one there wants from the player; the odd, exact thing noticed first; the hard decision it comes to, with what each way costs; and what is different when it is over.\nReply with JSON: {\"arc\":\"...\",\"scene\":\"...\"}: 250 to 400 words of plain notes, and 80 to 150 on the scene.\n");
    u
}

pub fn arc_schema() -> Value {
    let mut v = json!({
        "type": "object",
        "properties": {
            "arc": {"type": "string", "minLength": 1, "maxLength": 4000},
            "scene": {"type": "string", "minLength": 1, "maxLength": 1600},
        },
        "required": ["arc", "scene"],
    });
    crate::contract::close_objects(&mut v);
    v["x-guidance"] = crate::contract::compact();
    v
}

pub fn parse_arc(reply: &str) -> Result<String, String> {
    let t = reply.trim();
    let (Some(a), Some(b)) = (t.find('{'), t.rfind('}')) else {
        return Err("no JSON object in reply".into());
    };
    let v: Value = serde_json::from_str(t.get(a..=b).unwrap_or_default())
        .map_err(|e| format!("bad JSON: {e}"))?;
    let part = |k: &str| v[k].as_str().map(str::trim).filter(|s| !s.is_empty());
    let arc = part("arc").ok_or("\"arc\" is missing")?;
    Ok(match part("scene") {
        Some(n) => format!("{arc}\n\nThe scene that comes now: {n}"),
        None => arc.to_string(),
    })
}

/// The short turn for a beat inside a segment.
fn turn(
    graph: &Graph,
    parent: &[Hop],
    target: Option<&str>,
    lim: &Limits,
    history: &[(String, String, String)],
) -> String {
    let mut u = String::new();
    let seen = &crate::model::road(graph, parent)[..];
    if let Some(h) = seen.last() {
        if let Some(c) = went_on(graph, seen, seen.len() - 1, parent) {
            let _ = writeln!(u, "{c}");
        }
        let new: Vec<&crate::model::Media> = graph
            .media
            .values()
            .filter(|m| {
                m.beat.as_deref() == Some(h.beat.as_str()) && m.status != MediaStatus::Failed
            })
            .collect();
        if !new.is_empty() {
            u.push_str(
                "# NEW PICTURES (ids you can reuse or pass as refs)
",
            );
            for m in new {
                let _ = writeln!(
                    u,
                    "- {} \"{}\" objects: {}",
                    m.id,
                    m.caption,
                    m.objects.join(", ")
                );
            }
        }
    }
    if let Some(on) = crate::model::showing_at(graph, seen) {
        let _ = writeln!(u, "On screen now: {}", on.id);
    }
    sheet_section(&mut u, graph, seen, false);
    // What the engine looked up for this moment, minus what this segment already saw.
    let said = |x: &str| {
        history
            .iter()
            .any(|(_, t, a)| t.contains(x) || a.contains(x))
    };
    let cue = cue(graph, seen);
    let pics: Vec<String> = relevant_pictures(graph, &cue, &HashSet::new(), lim.lookups)
        .into_iter()
        .filter(|id| !said(id))
        .collect();
    if !pics.is_empty() {
        u.push_str("# PICTURES THAT MAY FIT NOW\n");
        for id in &pics {
            picture_line(&mut u, &graph.media[id]);
        }
    }
    // Lines from before this segment's chat (its first turn showed the recent beats).
    let beats = history.iter().filter(|(b, _, _)| !b.is_empty()).count();
    let seg_from = seen.len().saturating_sub(beats);
    let before = seg_from.saturating_sub(lim.recent_beats);
    let mem: Vec<(usize, String)> = memories(graph, seen, before, &cue, lim.lookups)
        .into_iter()
        .filter(|(_, l)| !said(l))
        .collect();
    if !mem.is_empty() {
        u.push_str("# EARLIER MOMENTS THAT MAY MATTER NOW\n");
        for (i, l) in &mem {
            let _ = writeln!(u, "- (beat {}) {l}", i + 1);
        }
    }
    u.push_str(&ask_beat(graph, parent, target));
    u
}

/// The ask for a beat. (What it must keep to is said here, where it is written: the same
/// said only in the system prompt is passed over, 2026-12-22.)
const NEXT_BEAT: &str = "Write the next beat. Something in it changes: a thing found, said, done or refused. When it offers choices, each is something different to do, with its own cost, and the player has seen enough to weigh them; never one thing in other words, or a step they'd take anyway; each has its own \"way\" (what happens then that the others never see, as a fact, not what might), and \"then_anyway\" is the next turn of the story after all of them, that would have come whatever they picked: something a person does for reasons of their own (not a reaction to the pick, not the weather, not a sound, not one used before); each label is whole (no \"...\", no quote marks). Narration tells only what is seen, heard, felt on the skin or done: it never sums up the mood, the stakes or the choice. The lines call the player \"you\" (unless the author wants it otherwise), never \"the player\" or by their job; when they speak, \"speaker\" is their name.\n";

/// What every turn ends on: the scene as it stands, reminders, directions, and the ask.
fn ask_beat(graph: &Graph, parent: &[Hop], target: Option<&str>) -> String {
    let mut u = String::new();
    u.push_str(&scene_now(graph, parent));
    u.push_str(&pacing(graph, parent));
    if let Some(t) = target {
        u.push_str(
            "Write a fresh take on the next beat (the previous take was rejected).
",
        );
        if let Some(p) = here_direction(graph, t) {
            let _ = writeln!(u, "Direction for this beat: {p}");
        }
        if let Some(p) = next_direction(graph, parent) {
            let _ = writeln!(u, "Direction for this beat: {p}");
        }
    } else {
        if let Some(p) = next_direction(graph, parent) {
            let _ = writeln!(u, "Direction for this beat (from the author): {p}");
        }
        u.push_str(if parent.is_empty() {
            "Begin the story with its opening beat.\n"
        } else {
            NEXT_BEAT
        });
        u.push_str(&where_to(graph, parent));
    }
    u
}

/// On the shared road, the last thing asked: whether the scene is over, and whether an
/// earlier pick comes back now. (Said further up, a scene ran on for 20 beats past what it
/// was to end on and no pick ever came back, 2026-12-22.)
fn where_to(graph: &Graph, parent: &[Hop]) -> String {
    if parent.is_empty() || arc_due(graph, parent) {
        return String::new();
    }
    // Someone dragged off on one way stood there again where the ways met (2026-12-22).
    if let Some(f) = crate::model::forks(graph, parent).0.last() {
        return if f.meets.trim().is_empty() {
            String::new()
        } else {
            "When this way ends, everyone who was here at the pick is still here, or back, ready for what everyone goes on to.\n".into()
        };
    }
    let mut out = String::from("Then decide its \"next\":\n");
    let ends = scene_start(graph, parent)
        .and_then(|i| graph.beats.get(&parent[i].beat)?.scene.as_ref())
        .map(|p| p.ends.trim())
        .filter(|e| !e.is_empty());
    let _ = match ends {
        Some(e) => writeln!(
            out,
            "- Has what this scene was to end on happened ({e})? Then \"end_scene\", and the story moves on to another time or place."
        ),
        None => writeln!(
            out,
            "- Has this scene done what it was for? Then \"end_scene\", and the story moves on to another time or place."
        ),
    };
    if !earlier_picks(graph, parent).is_empty() {
        out.push_str("- Look at what players picked before (not the last choice): is someone here who would treat them differently for it, or does what they gained or lost by it count now? Then \"depends\" on that pick.\n");
    }
    out.push_str("- Otherwise go on.\n");
    out
}

/// The beat's turn right after the bigger story was written in the same conversation (all
/// it goes on is just above).
pub fn after_arc(graph: &Graph, parent: &[Hop], target: Option<&str>) -> String {
    format!(
        "Those notes are yours alone. {ARC_RULE}\n{}",
        ask_beat(graph, parent, target)
    )
}

/// A direction given for just the beat after `parent` ("take another direction next").
pub(crate) fn next_direction<'a>(graph: &'a Graph, parent: &[Hop]) -> Option<&'a str> {
    let after = parent.last()?.beat.as_str();
    graph
        .prompts
        .iter()
        .filter(|p| p.scope == Scope::Next && p.anchor.as_deref() == Some(after))
        .filter(|p| !graph.retired.contains(&p.rev))
        .max_by_key(|p| p.at)
        .map(|p| p.text.as_str())
        .filter(|t| !t.trim().is_empty())
}

pub(crate) fn here_direction<'a>(graph: &'a Graph, beat: &str) -> Option<&'a str> {
    graph
        .prompts
        .iter()
        .filter(|p| p.scope == Scope::Here && p.anchor.as_deref() == Some(beat))
        .filter(|p| !graph.retired.contains(&p.rev))
        .max_by_key(|p| p.at)
        .map(|p| p.text.as_str())
}

/// The system prompt and the full-context user turn.
fn parts(graph: &Graph, parent: &[Hop], target: Option<&str>, lim: &Limits) -> (String, String) {
    let res = Resolver::new(graph, parent, target);
    let mut sys = String::from(ENGINE_PROMPT);
    sys.push_str("\n\n");
    sys.push_str(&crate::shot::guide());

    sys.push_str("\n\n# STORY SETUP\n");
    let prompts = res.prompts();
    for p in prompts.iter().filter(|p| p.id == STORY_PROMPT) {
        let _ = writeln!(sys, "\n## Story\n{}", p.text.trim());
    }
    for p in prompts.iter().filter(|p| p.id == STYLE_PROMPT) {
        let _ = writeln!(
            sys,
            "\n## Visual style (applies to every picture)\n{}",
            p.text.trim()
        );
    }
    let guide = prompts
        .iter()
        .find(|p| p.id == MEDIA_PROMPT)
        .map(|p| p.text.trim())
        .filter(|t| !t.is_empty())
        .unwrap_or(DEFAULT_MEDIA_GUIDE);
    let video = res.settings().story.video;
    let _ = writeln!(
        sys,
        "\n## Pictures and video (the author's guidance: follow it)\n{guide}{}",
        if video {
            ""
        } else {
            "\nThis story has no video: use pictures only."
        }
    );
    for p in prompts.iter().filter(|p| {
        p.id != STORY_PROMPT
            && p.id != STYLE_PROMPT
            && p.id != MEDIA_PROMPT
            && p.id != PICTURE_PROMPT
            && p.scope == Scope::FromHere
    }) {
        let _ = writeln!(
            sys,
            "\n## {} (from the author: it overrides the defaults and the guidance above where they differ)\n{}",
            if p.id == STEER_PROMPT {
                "Latest direction"
            } else {
                "Direction"
            },
            p.text.trim()
        );
    }
    let settings = res.settings();
    // The narrator's object is only its voice: not a character in the story.
    let objects: Vec<_> = res
        .objects()
        .into_iter()
        .filter(|o| settings.story.narrator.as_deref() != Some(o.id.as_str()))
        .collect();
    let deliveries = voiced(graph, &settings, &objects);
    if !objects.is_empty() {
        sys.push_str("\n## Objects (characters, places, things; use their names)\n");
        for o in &objects {
            let _ = write!(sys, "- {}: {}", o.name, o.description.trim());
            if let Some(v) = o
                .voice
                .as_ref()
                .filter(|_| settings.story.voices && o.talks)
                && v.deliveries.len() > 1
            {
                let names: Vec<&str> = v.deliveries.iter().map(|d| d.name.as_str()).collect();
                let _ = write!(
                    sys,
                    " Speaks aloud; deliveries (\"tone\"): {}.",
                    names.join(", ")
                );
            }
            if !o.refs.is_empty() {
                let refs: Vec<String> = o
                    .refs
                    .iter()
                    .map(|r| {
                        let mut s = format!("{} \"{}\"", r.media, r.caption);
                        if !r.use_for.trim().is_empty() {
                            s.push_str(&format!(" (the author: {})", r.use_for.trim()));
                        }
                        s
                    })
                    .collect();
                let _ = write!(sys, " Reference pictures: {}", refs.join(", "));
            }
            sys.push('\n');
        }
    }
    sys.push_str(&crate::contract::audio_guide(
        deliveries.len() > 1,
        settings.story.sounds,
    ));

    // From here on, only what everyone on this road has read.
    let seen = &crate::model::road(graph, parent)[..];
    let mut user = String::new();
    // Scene by scene, each under its title.
    let mut title: Option<&str> = None;
    let mut summaries: Vec<String> = vec![];
    for h in seen {
        let Some(b) = graph.beats.get(&h.beat) else {
            continue;
        };
        if let Some(t) = b
            .scene
            .as_ref()
            .map(|p| p.title.as_str())
            .or(b.label.as_deref())
        {
            title = Some(t);
        }
        if let Some(s) = &b.summary {
            summaries.push(match title {
                Some(t) if b.ends_scene => format!("{}: {}", t.trim(), s.trim()),
                _ => s.trim().to_string(),
            });
        }
    }
    if !summaries.is_empty() {
        user.push_str("# STORY SO FAR\n");
        for s in &summaries[summaries.len().saturating_sub(lim.summaries)..] {
            let _ = writeln!(user, "- {s}");
        }
        user.push('\n');
    }

    // Where it's written again first, the new one goes with the turn instead.
    if !arc_due(graph, parent)
        && let Some(a) = arc_at(graph, parent)
    {
        user.push_str(&arc_section(a));
    }

    sheet_section(&mut user, graph, seen, true);

    let cue = cue(graph, seen);
    let mut pics = pictures(
        graph,
        seen,
        &objects.iter().map(|o| o.name.as_str()).collect::<Vec<_>>(),
        lim.pictures,
    );
    let listed: HashSet<String> = pics.iter().cloned().collect();
    pics.extend(relevant_pictures(graph, &cue, &listed, lim.lookups));
    if !pics.is_empty() {
        user.push_str("# PICTURES YOU CAN REUSE OR USE AS REFS\n");
        for id in &pics {
            let m = &graph.media[id];
            if m.status != MediaStatus::Ready {
                continue;
            }
            let status = "";
            let kind = match m.kind {
                crate::model::MediaKind::Video => "video",
                _ => "image",
            };
            let _ = writeln!(
                user,
                "- {} [{kind}] \"{}\" objects: {}{status}",
                m.id,
                m.caption,
                m.objects.join(", ")
            );
        }
        if let Some(on) = crate::model::showing_at(graph, seen) {
            let _ = writeln!(user, "On screen now: {}", on.id);
        }
        user.push('\n');
    }

    let before = seen.len().saturating_sub(lim.recent_beats);
    let mem = memories(graph, seen, before, &cue, lim.lookups);
    if !mem.is_empty() {
        user.push_str("# EARLIER MOMENTS THAT MAY MATTER NOW\n");
        for (i, l) in &mem {
            let _ = writeln!(user, "- (beat {}) {l}", i + 1);
        }
        user.push('\n');
    }

    if parent.is_empty() {
        user.push_str(&scene_now(graph, parent));
        user.push_str(&pacing(graph, parent));
        user.push_str("Begin the story with its opening beat.\n");
    } else {
        user.push_str("# RECENT BEATS\n");
        let from = seen.len().saturating_sub(lim.recent_beats);
        for (i, h) in seen.iter().enumerate().skip(from) {
            let Some(b) = graph.beats.get(&h.beat) else {
                continue;
            };
            if let Some(l) = &b.label {
                let _ = writeln!(user, "[scene: {l}]");
            }
            for l in &b.lines {
                let _ = writeln!(user, "{}", line_text(&l.speaker, &l.text));
            }
            if let Some(c) = went_on(graph, seen, i, parent) {
                let _ = writeln!(user, "{c}");
            }
        }
        user.push('\n');
        user.push_str(&scene_now(graph, parent));
        user.push_str(&pacing(graph, parent));
        if let Some(t) = target {
            let here: Vec<&str> = graph
                .prompts
                .iter()
                .filter(|p| p.scope == Scope::Here && p.anchor.as_deref() == Some(t))
                .filter(|p| !graph.retired.contains(&p.rev))
                .map(|p| p.text.as_str())
                .collect();
            user.push_str(
                "Write a fresh take on the next beat (the previous take was rejected).\n",
            );
            if let Some(p) = here.last() {
                let _ = writeln!(user, "Direction for this beat: {p}");
            }
            if let Some(p) = next_direction(graph, parent) {
                let _ = writeln!(user, "Direction for this beat: {p}");
            }
        } else {
            if let Some(p) = next_direction(graph, parent) {
                let _ = writeln!(user, "Direction for this beat (from the author): {p}");
            }
            user.push_str(NEXT_BEAT);
        }
    }

    (sys, user)
}

fn picture_line(out: &mut String, m: &crate::model::Media) {
    if m.status != MediaStatus::Ready {
        return;
    }
    let status = "";
    let kind = match m.kind {
        crate::model::MediaKind::Video => "video",
        _ => "image",
    };
    // What it shows, briefly: the storyteller can't see pictures, so this is what it
    // compares a new shot against before asking for one (2026-11-21 alpha).
    let shot: String = m.prompt.split_whitespace().collect::<Vec<_>>().join(" ");
    let shot: String = shot.chars().take(160).collect();
    let _ = writeln!(
        out,
        "- {} [{kind}] \"{}\" objects: {}{status}{}",
        m.id,
        m.caption,
        m.objects.join(", "),
        if shot.is_empty() {
            String::new()
        } else {
            format!(" shows: {shot}")
        }
    );
}

/// Words too common to say what a moment is about.
const STOP: &[&str] = &[
    "about", "after", "again", "against", "also", "back", "been", "before", "being", "between",
    "both", "could", "does", "down", "each", "even", "every", "from", "have", "having", "here",
    "into", "just", "like", "little", "long", "made", "make", "more", "most", "much", "must",
    "never", "only", "other", "over", "same", "says", "should", "some", "still", "such", "than",
    "that", "their", "them", "then", "there", "these", "they", "thing", "this", "those", "through",
    "under", "very", "want", "were", "what", "when", "where", "which", "while", "will", "with",
    "without", "would", "your", "yours", "she's", "he's", "it's", "don't", "isn't", "can't",
    "won't",
];

/// The distinctive words of a text (lowercase, 4+ letters, not stop words).
pub fn keywords(text: &str) -> HashSet<String> {
    text.split(|c: char| !(c.is_alphanumeric() || c == '\''))
        .map(|w| w.trim_matches('\'').to_lowercase())
        .filter(|w| w.chars().count() >= 4 && !STOP.contains(&w.as_str()))
        .collect()
}

/// What the next beat is about: the last two beats, the choice taken, the scene.
fn cue(graph: &Graph, parent: &[Hop]) -> HashSet<String> {
    let mut text = String::new();
    for h in parent.iter().rev().take(2) {
        let Some(b) = graph.beats.get(&h.beat) else {
            continue;
        };
        for l in &b.lines {
            text.push_str(&line_text(&l.speaker, &l.text));
            text.push(' ');
        }
        if let Some(c) = choice_label(graph, h) {
            text.push_str(&c);
            text.push(' ');
        }
    }
    if let Some(l) = parent
        .iter()
        .rev()
        .find_map(|h| graph.beats.get(&h.beat)?.label.as_deref())
    {
        text.push_str(l);
    }
    keywords(&text)
}

/// Pictures from anywhere in the story (any branch) whose caption, objects or prompt share
/// at least two distinctive words with the moment, best first.
fn relevant_pictures(
    graph: &Graph,
    cue: &HashSet<String>,
    skip: &HashSet<String>,
    cap: usize,
) -> Vec<String> {
    if cue.is_empty() || cap == 0 {
        return vec![];
    }
    let mut hits: Vec<(usize, &crate::model::Media)> = graph
        .media
        .values()
        .filter(|m| m.status == MediaStatus::Ready && !skip.contains(&m.id))
        .map(|m| {
            let words = keywords(&format!(
                "{} {} {}",
                m.caption,
                m.objects.join(" "),
                m.prompt
            ));
            (words.intersection(cue).count(), m)
        })
        .filter(|(n, _)| *n >= 2)
        .collect();
    hits.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.at.cmp(&a.1.at)));
    hits.into_iter()
        .take(cap)
        .map(|(_, m)| m.id.clone())
        .collect()
}

/// Lines from this path before index `before` that share at least two distinctive words
/// with the moment: the best `cap`, in story order, with their beat index.
fn memories(
    graph: &Graph,
    path: &[Hop],
    before: usize,
    cue: &HashSet<String>,
    cap: usize,
) -> Vec<(usize, String)> {
    if cue.is_empty() || cap == 0 {
        return vec![];
    }
    let mut hits: Vec<(usize, usize, String)> = Vec::new();
    for (i, h) in path.iter().enumerate().take(before) {
        let Some(b) = graph.beats.get(&h.beat) else {
            continue;
        };
        for l in &b.lines {
            let t = line_text(&l.speaker, &l.text);
            let n = keywords(&t).intersection(cue).count();
            if n >= 2 {
                hits.push((n, i, t));
            }
        }
    }
    // Best first (later beats win ties), then back into story order.
    hits.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)));
    hits.truncate(cap);
    hits.sort_by_key(|h| h.1);
    hits.dedup_by(|a, b| a.2 == b.2);
    hits.into_iter().map(|(_, i, t)| (i, t)).collect()
}

/// Beats that must pass after a choice before the next one may be offered.
pub const CHOICE_GAP: usize = 2;

/// Beats in a row at the end of `parent` that offered no choice.
pub fn since_choice(graph: &Graph, parent: &[Hop]) -> usize {
    parent
        .iter()
        .rev()
        .take_while(|h| {
            !graph
                .beats
                .get(&h.beat)
                .is_some_and(|b| matches!(b.next, Next::Choices { .. }))
        })
        .count()
}

/// Beats that must pass after a choice before the next, for a story's choice limit: half
/// the limit (2026-11-26 alpha: limit 10, yet a choice every 3.5 beats, the model told
/// "one beat in three or four" and only the limit's ceiling enforced), never past it.
pub fn choice_gap(choice_max: u32) -> usize {
    let m = choice_max as usize;
    if m == 0 {
        CHOICE_GAP
    } else {
        CHOICE_GAP.max(m / 2).min(m)
    }
}

/// May the beat after `parent` offer choices? Not within `gap` ([`choice_gap`]) beats of
/// the last one, on any way into it: a beat joined from another line is written once for
/// all of them, so a reader coming the other way would meet two choices too close.
pub fn choices_allowed(graph: &Graph, parent: &[Hop], gap: usize) -> bool {
    let chooses = |id: &str| {
        graph
            .beats
            .get(id)
            .is_some_and(|b| matches!(b.next, Next::Choices { .. }))
    };
    if parent.iter().rev().take(gap).any(|h| chooses(&h.beat)) {
        return false;
    }
    let Some(last) = parent.last() else {
        return true;
    };
    // Every current way into each beat (edges of a beat's current epoch).
    let mut into: HashMap<&str, Vec<&str>> = HashMap::new();
    for ((from, epoch, _), tos) in &graph.edges {
        if graph.beats.get(from).is_some_and(|b| b.epoch == *epoch) {
            for to in tos {
                into.entry(to.as_str()).or_default().push(from.as_str());
            }
        }
    }
    let mut seen: HashSet<&str> = HashSet::from([last.beat.as_str()]);
    let mut ring = vec![last.beat.as_str()];
    for _ in 1..gap {
        let mut back = Vec::new();
        for id in ring {
            for &from in into.get(id).into_iter().flatten() {
                if seen.insert(from) {
                    if chooses(from) {
                        return false;
                    }
                    back.push(from);
                }
            }
        }
        ring = back;
    }
    true
}

/// What the beat after `parent` may do (see [`crate::contract::Allow`]).
pub fn allow(graph: &Graph, parent: &[Hop], _lim: &Limits) -> crate::contract::Allow {
    let on = crate::model::showing_at(graph, parent);
    let blank = on.is_none();
    let settings = Resolver::new(graph, parent, None).settings();
    let gap = settings.story.picture_gap as usize;
    let new_media = blank
        || parent.iter().rev().take(gap).all(|h| {
            !graph
                .beats
                .get(&h.beat)
                .is_some_and(|b| matches!(b.show, Show::New { .. }))
        });
    // Only what exists (painted): the grammar can't produce any other id, so nothing the
    // model names is invented or still to be made.
    let mut reuse: Vec<&crate::model::Media> = graph
        .media
        .values()
        .filter(|m| {
            m.status == MediaStatus::Ready
                && matches!(
                    m.kind,
                    crate::model::MediaKind::Image | crate::model::MediaKind::Video
                )
        })
        .collect();
    reuse.sort_by_key(|m| std::cmp::Reverse(m.at));
    // References are images (a video can be shown again, not drawn from).
    let refs: Vec<String> = reuse
        .iter()
        .filter(|m| m.kind == crate::model::MediaKind::Image)
        .take(200)
        .map(|m| m.id.clone())
        .collect();
    // The same picture too long: this beat changes it, a new one or another one again
    // (2026-11-21 alpha: told to, the model still kept one picture for 10+ beats).
    let stale = settings.story.picture_max > 0
        && !blank
        && crate::model::screen_age(graph, parent) >= settings.story.picture_max as usize;
    let reuse: Vec<String> = reuse
        .into_iter()
        .filter(|m| !stale || on.is_none_or(|o| o.id != m.id))
        .take(200)
        .map(|m| m.id.clone())
        .collect();
    // Where ways meet, each reader comes with another picture on screen: this beat has its own.
    let meets = parent
        .last()
        .and_then(|h| graph.beats.get(&h.beat))
        .is_some_and(|b| b.back.is_some());
    let new_media = new_media || meets;
    let must_change = (stale || meets) && (new_media || !reuse.is_empty());
    let opens = scene_opens(graph, parent);
    let res = Resolver::new(graph, parent, None);
    let objects: Vec<_> = res
        .objects()
        .into_iter()
        .filter(|o| settings.story.narrator.as_deref() != Some(o.id.as_str()))
        .collect();
    let deliveries = voiced(graph, &settings, &objects);
    // On a way out of a choice: a short one, back to the road all share, where scenes end
    // and the next decisions are (one there only when it has gone on for so long).
    let on_way = !crate::model::forks(graph, parent).0.is_empty();
    let must_choose = settings.story.choice_max > 0
        && parent.len() >= settings.story.choice_max as usize
        && since_choice(graph, parent) >= settings.story.choice_max as usize;
    crate::contract::Allow {
        deliveries: (deliveries.len() > 1).then_some(deliveries),
        sounds: settings.story.sounds,

        choices: (!on_way || must_choose)
            && choices_allowed(graph, parent, choice_gap(settings.story.choice_max)),
        // Too long without one: this beat offers a choice (2026-11-24 alpha: told "one
        // beat in three or four", the model offered 4 in 63 beats).
        must_choose,
        new_media,
        scene_start: opens,
        // Any beat but its opening one: how long a scene runs is the storyteller's call.
        end_scene: !opens && !on_way,
        goes_on: if opens {
            vec![]
        } else {
            next_scenes(graph, parent, "")
        },
        back: on_way,
        depends: earlier_picks(graph, parent)
            .into_iter()
            .map(|f| {
                let labels = match graph.beats.get(&f.beat).map(|b| &b.next) {
                    Some(Next::Choices { choices, .. }) => {
                        choices.iter().map(|c| c.label.clone()).collect()
                    }
                    _ => vec![],
                };
                (f.beat, labels)
            })
            .collect(),
        reuse: Some(reuse),
        refs: Some(refs),
        // Not shortened after choices: every beat costs about the same to generate, so
        // a short beat is just less reading to cover the next one (2026-11-21 v7: stall
        // 35% -> 50% with 3-line reactions).
        max_lines: 6,
        // Never a black screen: the first beat paints (or reuses) a picture. A new scene
        // shows its place.
        must_show: blank || must_change || opens,
        // Not before the story has had room to be a story (2026-11-21 alpha: "the end"
        // came far too often).
        end: parent.len() + 1 >= settings.story.min_beats as usize
            // Not again soon after the reader kept going past an ending.
            && !parent.iter().rev().take(KEPT_GOING_FOR).any(|h| {
                graph.beats.get(&h.beat).is_some_and(|b| b.kept_going)
            }),
    }
}

/// The deliveries the story's voices offer (every talking object's, the narrator's
/// aside: the narration is read in its usual way), names deduplicated in order. Empty
/// when voices are off.
pub fn voiced(
    _graph: &Graph,
    settings: &crate::model::Settings,
    objects: &[&crate::model::ObjectRev],
) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    if !settings.story.voices {
        return out;
    }
    for o in objects.iter().filter(|o| o.talks) {
        for d in o.voice.iter().flat_map(|v| &v.deliveries) {
            let n = d.name.trim().to_lowercase();
            if !n.is_empty() && !out.contains(&n) {
                out.push(n);
            }
        }
    }
    out
}

/// Beats after "Keep going" that the story keeps going (no ending, a chapter's nudge).
const KEPT_GOING_FOR: usize = 20;

/// Short reminders from where the path stands, sent with every beat: rules given once at
/// the top of a long chat fade, and the model can't count beats itself.
pub fn pacing(graph: &Graph, parent: &[Hop]) -> String {
    let mut out = String::new();
    let n = parent.len();
    let res = Resolver::new(graph, parent, None);
    let settings = res.settings();
    let since = |f: &dyn Fn(&crate::model::Beat) -> bool| {
        parent
            .iter()
            .rev()
            .position(|h| graph.beats.get(&h.beat).is_some_and(f))
            .unwrap_or(n)
    };
    let _ = writeln!(out, "(Beat {} of the story.)", n + 1);
    // Video allowed but never chosen (2026-11-29 alpha: not one in 1100 beats, told
    // "very rare, when in doubt a picture"): a reminder, never forced.
    if settings.story.video && n >= VIDEO_DUE {
        let made_video = |b: &crate::model::Beat| match &b.show {
            Show::New { media } => graph
                .media
                .get(media)
                .is_some_and(|m| m.kind == crate::model::MediaKind::Video),
            _ => false,
        };
        let since_video = since(&made_video);
        if since_video >= VIDEO_DUE {
            let _ = writeln!(
                out,
                "No video for {since_video} beats. If this beat has a big moment whose motion a still can't carry, make it a video."
            );
        }
    }
    if crate::model::showing_at(graph, parent).is_none() {
        out.push_str(
            "Nothing is on screen yet: this beat must make a picture (media type image).\n",
        );
    } else {
        let age = crate::model::screen_age(graph, parent);
        let max = settings.story.picture_max as usize;
        if max > 0 && age >= max {
            let _ = writeln!(
                out,
                "The same picture has been up for {age} beats: this beat must change it (a new picture, or reuse a different one that fits)."
            );
        } else if age >= 2 {
            let _ = writeln!(
                out,
                "The picture hasn't changed for {age} beats: change it now if the place, the moment, the framing or who is in view has changed at all."
            );
        }
    }
    let choice = since(&|b| matches!(b.next, Next::Choices { .. }));
    if n > 0 && choice == 0 {
        out.push_str("The player just chose: show what comes of it.\n");
    } else if settings.story.choice_max > 0
        && n >= settings.story.choice_max as usize
        && choice >= settings.story.choice_max as usize
    {
        // Held to it in the grammar too (see `allow`).
        let _ = writeln!(
            out,
            "No choice for {choice} beats: this beat must end at a decision for the player (choices), so bring the moment to one."
        );
    } else if settings.story.choice_max > 0 {
        // Only as the limit nears: earlier, the nudge made every few beats a decision.
        let m = settings.story.choice_max as usize;
        if choice >= choice_gap(settings.story.choice_max) && choice + 2 >= m {
            let _ = writeln!(
                out,
                "No choice for {choice} beats: bring the story to a real decision for the player within the next beat or two."
            );
        }
    } else if choice >= 6 {
        let _ = writeln!(
            out,
            "No choice for {choice} beats: give the player a decision soon, where one arises naturally."
        );
    }
    // Past an ending the reader wanted more of: a new chapter, not an epilogue (2026-11-21
    // alpha: after "Keep going" the story stopped offering decisions).
    let kept = since(&|b| b.kept_going);
    if kept < n && kept < 3 {
        out.push_str(
            "The story had ended here, but the reader wants it to go on: this is a new chapter, not an epilogue. Open new threads and give the player real decisions again.\n",
        );
    }
    // The author's latest steer, every beat: given once at the top it lost to the default
    // guidance (2026-11-21 alpha: "more pictures" changed nothing).
    if let Some(p) = res
        .prompts()
        .into_iter()
        .filter(|p| p.id == STEER_PROMPT && p.scope == Scope::FromHere)
        .max_by_key(|p| p.at)
        .map(|p| p.text.trim())
        .filter(|t| !t.is_empty())
    {
        let _ = writeln!(
            out,
            "The author's latest direction (it overrides the defaults and the guidance above): {p}"
        );
    }
    if let Some(p) = res
        .prompts()
        .into_iter()
        .filter(|p| p.id == PICTURE_PROMPT)
        .max_by_key(|p| p.at)
        .map(|p| p.text.trim())
        .filter(|t| !t.is_empty())
    {
        let _ = writeln!(
            out,
            "The author's direction for every picture and video (added to each prompt as is; write prompts that fit it): {p}"
        );
    }
    out
}

/// Media worth listing: recently shown on this path, then anything featuring objects
/// mentioned recently.
fn pictures(graph: &Graph, path: &[Hop], object_names: &[&str], cap: usize) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut seen = HashSet::new();
    for h in path.iter().rev() {
        if let Some(b) = graph.beats.get(&h.beat)
            && let Show::Reuse { media } | Show::New { media } = &b.show
            && graph
                .media
                .get(media)
                .is_some_and(|m| m.status == MediaStatus::Ready)
            && seen.insert(media.clone())
        {
            out.push(media.clone());
        }
        if out.len() >= cap / 2 {
            break;
        }
    }
    let recent: String = path
        .iter()
        .rev()
        .take(6)
        .filter_map(|h| graph.beats.get(&h.beat))
        .flat_map(|b| {
            b.lines
                .iter()
                .map(|l| format!("{:?} {}", l.speaker, l.text))
        })
        .collect::<Vec<_>>()
        .join(" ");
    let mentioned: Vec<&str> = object_names
        .iter()
        .copied()
        .filter(|n| recent.contains(n))
        .collect();
    let mut rest: Vec<&crate::model::Media> = graph
        .media
        .values()
        .filter(|m| m.status == MediaStatus::Ready && !seen.contains(&m.id))
        .filter(|m| m.objects.iter().any(|o| mentioned.contains(&o.as_str())))
        .collect();
    rest.sort_by_key(|m| std::cmp::Reverse(m.at));
    for m in rest {
        if out.len() >= cap {
            break;
        }
        out.push(m.id.clone());
    }
    out
}

/// Does a new beat mostly say again what one of the last few beats on the path said?
/// Some(how many beats back) when at least half its lines (of a few words or more) are
/// near copies of that beat's lines.
pub fn repeats_recent(
    graph: &Graph,
    parent: &[Hop],
    lines: &[crate::model::Line],
) -> Option<usize> {
    fn words(t: &str) -> HashSet<String> {
        t.split(|c: char| !c.is_alphanumeric() && c != '\'')
            .filter(|w| !w.is_empty())
            .map(str::to_lowercase)
            .collect()
    }
    let near = |a: &HashSet<String>, b: &HashSet<String>| {
        let both = a.intersection(b).count();
        let either = a.union(b).count();
        either > 0 && both * 10 >= either * 7
    };
    let new: Vec<HashSet<String>> = lines
        .iter()
        .map(|l| words(&l.text))
        .filter(|w| w.len() >= 4)
        .collect();
    if new.is_empty() {
        return None;
    }
    parent.iter().rev().take(4).enumerate().find_map(|(i, h)| {
        let old: Vec<HashSet<String>> = graph
            .beats
            .get(&h.beat)?
            .lines
            .iter()
            .map(|l| words(&l.text))
            .collect();
        let copies = new
            .iter()
            .filter(|w| old.iter().any(|o| near(w, o)))
            .count();
        (copies * 2 >= new.len()).then_some(i + 1)
    })
}

/// Beats without a video before the storyteller is reminded it can make one.
pub const VIDEO_DUE: usize = 15;

/// Is the choice behind this exit one that sends the story its own way for good? Older
/// choices (written before the tag) count as passing.
fn lasting(b: &crate::model::Beat, exit: usize) -> bool {
    match &b.next {
        Next::Choices { choices, .. } => choices.get(exit).is_some_and(|c| c.lasting == Some(true)),
        _ => false,
    }
}

/// Which story a path is in: the lasting choices taken along it. A lasting choice starts
/// a story of its own, and a line only ever flows back into its own story (2026-11-27
/// alpha: left to the writer, every branch rejoined; then labeled scenes of other
/// stories were offered too).
pub fn story_of(graph: &Graph, path: &[Hop]) -> Vec<(String, usize)> {
    path.iter()
        .filter_map(|h| {
            let b = graph.beats.get(&h.beat)?;
            let e = h.exit?;
            lasting(b, e).then(|| (b.id.clone(), e))
        })
        .collect()
}

/// Answer one tool call.
pub fn run_tool(graph: &Graph, path: &[Hop], name: &str, args: &Value) -> Value {
    let q = args
        .get("query")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_lowercase();
    let words: Vec<&str> = q.split_whitespace().collect();
    let score = |hay: &str| {
        let hay = hay.to_lowercase();
        words.iter().filter(|w| hay.contains(*w)).count()
    };
    match name {
        "search_images" => {
            let mut hits: Vec<(usize, &crate::model::Media)> = graph
                .media
                .values()
                .filter(|m| m.status != MediaStatus::Failed)
                .map(|m| {
                    let hay = format!("{} {} {}", m.caption, m.objects.join(" "), m.prompt);
                    (score(&hay), m)
                })
                .filter(|(s, _)| *s > 0)
                .collect();
            hits.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.at.cmp(&a.1.at)));
            json!(
                hits.into_iter()
                    .take(10)
                    .map(|(_, m)| json!({
                        "id": m.id, "caption": m.caption, "objects": m.objects,
                        "ready": m.status == MediaStatus::Ready,
                    }))
                    .collect::<Vec<_>>()
            )
        }
        "recall" => {
            let mut hits = Vec::new();
            for (i, h) in path.iter().enumerate() {
                let Some(b) = graph.beats.get(&h.beat) else {
                    continue;
                };
                for l in &b.lines {
                    let t = line_text(&l.speaker, &l.text);
                    if score(&t) > 0 {
                        hits.push(json!({"beat_index": i, "line": t}));
                    }
                }
            }
            let n = hits.len();
            json!(
                hits.into_iter()
                    .skip(n.saturating_sub(10))
                    .collect::<Vec<_>>()
            )
        }
        other => json!({"error": format!("unknown tool {other}")}),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Beat, Line, Media, MediaKind, StateOps};

    fn beat(id: &str, lines: &[&str], show: Show) -> Beat {
        Beat {
            id: id.into(),
            origin: None,
            epoch: 0,
            lines: lines
                .iter()
                .map(|t| Line {
                    speaker: None,
                    text: (*t).into(),
                    tone: None,
                })
                .collect(),
            show,
            state: StateOps::default(),
            summary: None,
            label: None,
            next: Next::Continue,
            used: vec![],
            pending: false,
            at: 0,
            turn: None,
            reply: None,
            sys: 0,
            seg_start: false,
            kept_going: false,
            arc: None,
            arc_chat: None,
            back: None,
            clip: None,
            took_secs: None,
            voices: vec![],
            sounds: vec![],
            scene: None,
            ends_scene: false,
            sheet: Default::default(),
        }
    }

    fn media(id: &str, caption: &str, objects: &[&str], at: u64) -> Media {
        Media {
            made: Default::default(),
            after: None,
            id: id.into(),
            kind: MediaKind::Image,
            status: MediaStatus::Ready,
            blob: None,
            last_frame: None,
            mime: None,
            caption: caption.into(),
            objects: objects.iter().map(|o| (*o).into()).collect(),
            prompt: String::new(),
            refs: vec![],
            width: 640,
            height: 352,
            beat: None,
            error: None,
            at,
            detailed: false,
            seconds: None,
            made_secs: None,
            audio: None,
        }
    }

    /// 30 beats: an early promise about a brass key, filler, then the key comes back.
    fn story() -> (Graph, Vec<Hop>) {
        let mut g = Graph::default();
        let mut path = vec![];
        let mut add = |g: &mut Graph, id: String, lines: &[&str], show: Show| {
            g.beats.insert(id.clone(), beat(&id, lines, show));
            path.push(Hop {
                beat: id,
                exit: None,
            });
        };
        add(
            &mut g,
            "b0".into(),
            &["Tomas hands Mira a brass key from the drowned chapel."],
            Show::New { media: "m0".into() },
        );
        for i in 1..28 {
            add(
                &mut g,
                format!("b{i}"),
                &["Waves fold over the rocks."],
                Show::Keep,
            );
        }
        add(
            &mut g,
            "b28".into(),
            &["Mira finds a lock shaped for a brass key."],
            Show::Keep,
        );
        add(
            &mut g,
            "b29".into(),
            &["The lock sits under the drowned chapel's altar."],
            Show::Keep,
        );
        g.media
            .insert("m0".into(), media("m0", "Gallery at dusk", &["Mira"], 1));
        g.media.insert(
            "m1".into(),
            media("m1", "The drowned chapel altar", &["Chapel"], 2),
        );
        g.media.insert(
            "m2".into(),
            media("m2", "Tomas mending nets", &["Tomas"], 3),
        );
        (g, path)
    }

    #[test]
    fn keywords_skip_short_and_common_words() {
        let k = keywords("She said that the Brass key's lock was here, in the chapel.");
        assert!(k.contains("brass") && k.contains("chapel") && k.contains("key's"));
        assert!(!k.contains("that") && !k.contains("here") && !k.contains("the"));
    }

    #[test]
    fn the_moment_recalls_old_lines_and_pictures() {
        let (g, path) = story();
        let cue = cue(&g, &path);
        let mem = memories(&g, &path, path.len() - 12, &cue, 4);
        assert_eq!(mem.len(), 1, "{mem:?}");
        assert_eq!(mem[0].0, 0);
        assert!(mem[0].1.contains("brass key"));
        let pics = relevant_pictures(&g, &cue, &HashSet::new(), 4);
        assert_eq!(pics, vec!["m1".to_string()], "the chapel, not the nets");

        // Both reach the prompts: the full one, and a session turn that hasn't seen them.
        let (_, full) = parts(&g, &path, None, &Limits::default());
        assert!(full.contains("EARLIER MOMENTS") && full.contains("brass key from the drowned"));
        assert!(full.contains("- m1 "));
        let t = turn(&g, &path, None, &Limits::default(), &[]);
        assert!(t.contains("- m1 ") && t.contains("(beat 1) Tomas hands"));
        // Already said in this segment: not repeated.
        let seen = vec![(
            "b1".into(),
            "- m1 ...".into(),
            "Tomas hands Mira a brass key from the drowned chapel.".into(),
        )];
        let t = turn(&g, &path, None, &Limits::default(), &seen);
        assert!(
            !t.contains("- m1 ") && !t.contains("EARLIER MOMENTS"),
            "{t}"
        );
    }

    #[test]
    fn who_is_here_now_is_described_in_each_turn() {
        let (mut g, path) = story();
        // The last beat names Mira; Tomas isn't in it.
        for (id, name, d) in [
            ("o1", "Mira", "A one-eyed keeper in a green oilskin."),
            ("o2", "Tomas", "A fisherman."),
        ] {
            g.objects.push(crate::model::ObjectRev {
                id: id.into(),
                rev: format!("r{id}"),
                anchor: None,
                name: name.into(),
                description: d.into(),
                refs: vec![],
                talks: false,
                voice: None,
                removed: false,
                at: 0,
            });
        }
        // How they are now, from the sheet (one name written two ways is one entry).
        let first = path[0].beat.clone();
        let last = path[path.len() - 1].beat.clone();
        g.beats.get_mut(&first).unwrap().sheet = [
            (
                "Mira".to_string(),
                [("hair".to_string(), "grey braid".to_string())].into(),
            ),
            (
                "Tomas".to_string(),
                [("holding".to_string(), "nets".to_string())].into(),
            ),
        ]
        .into();
        g.beats.get_mut(&last).unwrap().sheet = [(
            "mira".to_string(),
            [("wearing".to_string(), "oilskin".to_string())].into(),
        )]
        .into();
        let t = turn(&g, &path, None, &Limits::default(), &[]);
        assert!(t.contains("# STATE SHEET"), "{t}");
        assert!(
            t.contains("- Mira (setup: A one-eyed keeper in a green oilskin.) now: hair: grey braid; wearing: oilskin"),
            "{t}"
        );
        // Not here: only in the full context.
        assert!(!t.contains("- Tomas"), "{t}");
        let (_, full) = parts(&g, &path, None, &Limits::default());
        assert!(full.contains("- Tomas now: holding: nets"), "{full}");
        // And it goes into pictures as it is now.
        let sheet = crate::model::sheet_at(&g, &path);
        assert_eq!(
            crate::model::now_of(&sheet, "Mira Holt"),
            vec!["hair: grey braid", "wearing: oilskin"]
        );
        // "" clears.
        g.beats.get_mut(&last).unwrap().sheet = [(
            "Mira".to_string(),
            [("hair".to_string(), String::new())].into(),
        )]
        .into();
        let sheet = crate::model::sheet_at(&g, &path);
        assert!(sheet.get("Mira").is_none_or(|a| !a.contains_key("hair")));
    }

    /// What was last written in an earlier scene says which (an outfit or being out of
    /// breath days ago may no longer hold; the storyteller decides). Pictures and the
    /// player's notes see plain values.
    #[test]
    fn the_sheet_says_what_was_written_in_an_earlier_scene() {
        let (mut g, path) = story();
        let plan = |t: &str| {
            Some(crate::model::ScenePlan {
                title: t.into(),
                ..Default::default()
            })
        };
        let set = |g: &mut Graph, i: usize, a: &str, v: &str| {
            g.beats.get_mut(&path[i].beat).unwrap().sheet =
                [("Mira".to_string(), [(a.to_string(), v.to_string())].into())].into();
        };
        g.beats.get_mut(&path[1].beat).unwrap().scene = plan("The Chase");
        set(&mut g, 2, "breath", "out of breath");
        g.beats.get_mut(&path[10].beat).unwrap().scene = plan("The Ball");
        set(&mut g, 11, "look", "a green silk gown");
        let dated = sheet_dated(&g, &path);
        assert_eq!(
            dated["Mira"]["breath"],
            "out of breath [from scene \"The Chase\"]"
        );
        assert_eq!(dated["Mira"]["look"], "a green silk gown");
        assert_eq!(
            crate::model::sheet_at(&g, &path)["Mira"]["breath"],
            "out of breath"
        );
        let (_, full) = parts(&g, &path, None, &Limits::default());
        assert!(
            full.contains("out of breath [from scene \"The Chase\"]"),
            "{full}"
        );
    }

    #[test]
    fn pacing_asks_for_pictures_choices_and_the_authors_steer() {
        let g = Graph::default();
        let p = pacing(&g, &[]);
        assert!(p.contains("must make a picture"));
        let (mut g, path) = story();
        let p = pacing(&g, &path);
        assert!(p.contains("Beat 31") && p.contains("up for 29 beats: this beat must change it"));
        assert!(p.contains("No choice for 30 beats: this beat must end at a decision"));
        // The author's steer rides along with every beat from where it was given.
        g.apply(crate::model::Record::Prompt(crate::model::PromptRev {
            rev: "st1".into(),
            id: STEER_PROMPT.into(),
            text: "More pictures, please.".into(),
            anchor: Some(path[3].beat.clone()),
            scope: Scope::FromHere,
            at: 5,
        }));
        let p = pacing(&g, &path);
        assert!(
            p.contains("latest direction") && p.contains("More pictures, please."),
            "{p}"
        );
        assert!(!pacing(&g, &path[..2]).contains("More pictures"));
        let (sys, _) = parts(&g, &path, None, &Limits::default());
        let guide = sys.find("## Pictures and video").unwrap();
        let steer = sys.find("## Latest direction").unwrap();
        assert!(steer > guide && sys[steer..].contains("overrides"), "{sys}");
    }

    #[test]
    fn a_picture_left_up_too_long_must_change_and_failures_dont_count() {
        let (mut g, mut path) = story();
        let lim = Limits::default();
        // m0 (a painted picture) has been up for 29 beats: no "keep", and not m0 again.
        let a = allow(&g, &path, &lim);
        assert!(a.must_show && a.new_media);
        assert!(!a.reuse.as_ref().unwrap().contains(&"m0".to_string()));
        let schema = crate::contract::schema_with(&a).to_string();
        assert!(!schema.contains("\"const\":\"keep\""), "{schema}");
        // A new picture that failed never showed: the old one is still up, as long.
        g.media
            .insert("mf".into(), media("mf", "Gone wrong", &[], 9));
        g.media.get_mut("mf").unwrap().status = MediaStatus::Failed;
        g.beats.insert(
            "bf".into(),
            beat("bf", &["Smoke."], Show::New { media: "mf".into() }),
        );
        path.push(Hop {
            beat: "bf".into(),
            exit: None,
        });
        assert_eq!(crate::model::screen_age(&g, &path), 30);
        assert_eq!(crate::model::showing_at(&g, &path).unwrap().id, "m0");
        assert!(allow(&g, &path, &lim).must_show);
        // A fresh one: free again for a while.
        g.media
            .insert("mn".into(), media("mn", "The lamp room", &[], 10));
        g.beats.insert(
            "bn".into(),
            beat("bn", &["Up the stairs."], Show::New { media: "mn".into() }),
        );
        path.push(Hop {
            beat: "bn".into(),
            exit: None,
        });
        assert_eq!(crate::model::screen_age(&g, &path), 0);
        assert!(!allow(&g, &path, &lim).must_show);
        // The author can turn it off.
        g.apply(crate::model::Record::Settings(crate::model::SettingsRev {
            rev: "s0".into(),
            anchor: None,
            settings: crate::model::Settings {
                story: crate::model::StorySettings {
                    picture_max: 0,
                    ..Default::default()
                },
                ..Default::default()
            },
            at: 0,
        }));
        path.truncate(path.len() - 2);
        assert!(!allow(&g, &path, &lim).must_show);
    }

    #[test]
    fn too_long_without_a_choice_the_beat_must_offer_one() {
        let (mut g, path) = story();
        let lim = Limits::default();
        // 30 beats and not one choice: no carrying on, no ending the scene; choices (or the end).
        let a = allow(&g, &path, &lim);
        assert!(a.choices && a.must_choose);
        let schema = crate::contract::schema_with(&a).to_string();
        assert!(!schema.contains(r#""properties":{"continue""#), "{schema}");
        assert!(!schema.contains(r#""end_scene""#) && schema.contains(r#""choices""#));
        // Not at the start of a story, and the author can turn it off.
        assert!(!allow(&g, &path[..3], &lim).must_choose);
        g.apply(crate::model::Record::Settings(crate::model::SettingsRev {
            rev: "s0".into(),
            anchor: None,
            settings: crate::model::Settings {
                story: crate::model::StorySettings {
                    choice_max: 0,
                    ..Default::default()
                },
                ..Default::default()
            },
            at: 0,
        }));
        let a = allow(&g, &path, &lim);
        assert!(!a.must_choose);
        assert!(
            crate::contract::schema_with(&a)
                .to_string()
                .contains(r#""properties":{"continue""#)
        );
    }

    #[test]
    fn choices_are_spaced_on_every_way_into_a_joined_beat() {
        // Two lines into one beat "j": "a0" (no choice) and the other line's "c1"; the
        // beat after "j" is written once, on the path through "a0".
        let mut g = Graph::default();
        for id in ["a0", "c0", "c1", "j"] {
            g.beats.insert(id.into(), beat(id, &["..."], Show::Keep));
        }
        let mut edge = |from: &str, to: &str| {
            g.edges
                .entry((from.into(), 0, 0))
                .or_default()
                .push(to.into());
        };
        edge("a0", "j");
        edge("c0", "c1");
        edge("c1", "j");
        let path: Vec<Hop> = ["a0", "j"]
            .iter()
            .map(|b| Hop {
                beat: (*b).into(),
                exit: None,
            })
            .collect();
        let choose = Next::Choices {
            choices: vec![],
            meets: None,
        };
        // A choice two beats back on the other line: too close for a gap of 3, not of 2.
        g.beats.get_mut("c0").unwrap().next = choose.clone();
        assert!(!choices_allowed(&g, &path, 3));
        assert!(choices_allowed(&g, &path, 2));
        // Right before the join on the other line: too close.
        g.beats.get_mut("c1").unwrap().next = choose;
        assert!(!choices_allowed(&g, &path, 2));
        // An edge of an older take of "c1" isn't a way in any more.
        g.beats.get_mut("c1").unwrap().epoch = 1;
        g.beats.get_mut("c0").unwrap().next = Next::Continue;
        assert!(choices_allowed(&g, &path, 2));
    }

    #[test]
    fn choices_are_paced_by_the_authors_limit() {
        assert_eq!(choice_gap(10), 5);
        assert_eq!(choice_gap(6), 3);
        assert_eq!(choice_gap(3), 2);
        assert_eq!(choice_gap(1), 1, "never past the limit itself");
        assert_eq!(choice_gap(0), CHOICE_GAP);
        let (mut g, path) = story();
        g.apply(crate::model::Record::Settings(crate::model::SettingsRev {
            rev: "s0".into(),
            anchor: None,
            settings: crate::model::Settings {
                story: crate::model::StorySettings {
                    choice_max: 10,
                    ..Default::default()
                },
                ..Default::default()
            },
            at: 0,
        }));
        // A choice at beat 11: the beats after it count from there.
        g.beats.get_mut("b10").unwrap().next = Next::Choices {
            choices: ["Go", "Stay"]
                .map(|l| crate::model::Choice {
                    label: l.into(),
                    likely: None,
                    own: false,
                    lasting: None,
                    way: None,
                })
                .to_vec(),
            meets: None,
        };
        let lim = Limits::default();
        let after = |k: usize| &path[..11 + k];
        // Too soon for another (half the limit), and no nudge yet.
        assert!(!allow(&g, after(4), &lim).choices);
        assert!(allow(&g, after(5), &lim).choices);
        for k in 1..8 {
            assert!(
                !pacing(&g, after(k)).contains("decision"),
                "nudged after only {k}: {}",
                pacing(&g, after(k))
            );
        }
        // Close to the limit: asked for one; at it, held to it.
        assert!(pacing(&g, after(8)).contains("within the next beat or two"));
        assert!(!allow(&g, after(9), &lim).must_choose);
        assert!(allow(&g, after(10), &lim).must_choose);
    }

    #[test]
    fn saying_the_same_again_is_caught() {
        let (mut g, path) = story();
        let line = |t: &str| crate::model::Line {
            speaker: None,
            text: t.into(),
            tone: None,
        };
        let said = "The keeper climbs the stairs and looks out at the black sea.";
        g.beats.get_mut(&path[path.len() - 2].beat).unwrap().lines = vec![line(said)];
        // Two beats back, nearly word for word: a repeat.
        let again = vec![
            line("The keeper climbs the stairs and looks out at the black sea again."),
            line("Ok."),
        ];
        assert_eq!(repeats_recent(&g, &path, &again), Some(2));
        let fresh = vec![line(
            "A gull lands on the railing and screams at the harbor master.",
        )];
        assert_eq!(repeats_recent(&g, &path, &fresh), None);
    }

    #[test]
    fn a_story_with_video_is_reminded_it_can_make_one() {
        let (mut g, path) = story();
        assert!(path.len() > VIDEO_DUE, "{}", path.len());
        let nudge = "make it a video";
        let video = |on: bool| {
            crate::model::Record::Settings(crate::model::SettingsRev {
                rev: format!("s{on}"),
                anchor: None,
                settings: crate::model::Settings {
                    story: crate::model::StorySettings {
                        video: on,
                        ..Default::default()
                    },
                    ..Default::default()
                },
                at: 1,
            })
        };
        g.apply(video(false));
        assert!(!pacing(&g, &path).contains(nudge), "no video in this story");
        g.apply(video(true));
        assert!(pacing(&g, &path).contains(nudge));
        assert!(
            !pacing(&g, &path[..VIDEO_DUE - 1]).contains(nudge),
            "too soon"
        );
    }

    #[test]
    fn scenes_open_with_a_plan_and_end_when_the_storyteller_says() {
        let (mut g, path) = story();
        let lim = Limits::default();
        // The first beat opens a scene: its plan is asked for, it can't end it.
        let a = allow(&g, &[], &lim);
        assert!(a.scene_start && !a.end_scene && a.must_show);
        assert!(scene_now(&g, &[]).contains("opens a new scene"));
        let n = path.len();
        g.beats.get_mut(&path[n - 2].beat).unwrap().scene = Some(crate::model::ScenePlan {
            title: "The lock".into(),
            place: "chapel crypt".into(),
            who: vec!["Mira".into()],
            point: "find what the key opens".into(),
            ends: "the lock turns".into(),
        });
        // Its second beat: shown the plan, may end it (how long is the storyteller's call).
        let a = allow(&g, &path[..n - 1], &lim);
        assert!(!a.scene_start && a.end_scene);
        let now = scene_now(&g, &path[..n - 1]);
        assert!(
            now.contains("its beat 2): The lock. Where: chapel crypt"),
            "{now}"
        );
        assert!(now.contains("Ends: the lock turns"), "{now}");
        assert!(allow(&g, &path, &lim).end_scene);
        // Once ended, the next beat opens the next scene.
        g.beats.get_mut(&path[n - 1].beat).unwrap().ends_scene = true;
        assert!(allow(&g, &path, &lim).scene_start);
        assert!(scene_now(&g, &path).contains("opens a new scene"));
    }

    #[test]
    fn the_bigger_story_is_written_before_each_scene_and_kept_on_the_path() {
        let (mut g, path) = story();
        let lim = Limits::default();
        let n = path.len();
        // Before the first beat: from nothing.
        assert!(arc_due(&g, &[]));
        let first = arc_turn(&g, &[], &messages(&g, &[], None, &lim)[1].content);
        assert!(first.contains("What is really going on"), "{first}");
        assert!(!first.contains("Begin the story with"), "{first}");
        g.beats.get_mut(&path[0].beat).unwrap().arc = Some("The keeper sold the oil.".into());
        // Inside the scene: given, not written again.
        assert!(!arc_due(&g, &path));
        let u = &messages(&g, &path, None, &lim)[1].content;
        assert!(u.contains("The keeper sold the oil."), "{u}");
        // The next scene: looked at again, from what it was, and given only once.
        g.beats.get_mut(&path[n - 1].beat).unwrap().ends_scene = true;
        assert!(arc_due(&g, &path));
        let u = &messages(&g, &path, None, &lim)[1].content;
        assert!(!u.contains("The keeper sold the oil."), "{u}");
        let again = arc_turn(&g, &path, u);
        assert!(again.contains("The keeper sold the oil."), "{again}");
        assert!(!again.contains("Write the next beat"), "{again}");
        assert_eq!(parse_arc(r#"{"arc":" x "}"#), Ok("x".into()));
        assert_eq!(
            parse_arc(r#"{"scene":"y","arc":"x"}"#),
            Ok("x\n\nThe scene that comes now: y".into())
        );
        assert!(parse_arc("{}").is_err());
    }

    /// The beat all ways lead to is written without having seen any of them (told to leave
    /// out what only one had brought, the model put it in: 2026-12-22); an earlier pick
    /// that matters again is told with what happened then.
    #[test]
    fn shared_beats_are_written_without_seeing_a_way_of_its_own() {
        let mut g = Graph::default();
        let put = |g: &mut Graph, id: &str, from: Option<(&str, usize)>, text: &str| {
            let mut b = beat(id, &[text], Show::Keep);
            b.origin = from.map(|(f, exit)| (f.into(), 0, exit));
            b.sheet = [(
                "player".to_string(),
                [(id.to_string(), format!("held at {id}"))].into(),
            )]
            .into();
            g.beats.insert(id.into(), b);
            if let Some((f, exit)) = from {
                g.apply(crate::model::Record::Edge(crate::model::Edge {
                    from: f.into(),
                    epoch: 0,
                    exit,
                    to: id.into(),
                }));
            }
        };
        let ask = |a: (&str, &str), b: (&str, &str), meets: &str| Next::Choices {
            choices: [a, b]
                .map(|(l, w)| crate::model::Choice {
                    label: l.into(),
                    likely: None,
                    own: false,
                    lasting: None,
                    way: Some(w.into()),
                })
                .to_vec(),
            meets: Some(meets.into()),
        };
        put(&mut g, "r", None, "The rope is fresh.");
        g.root = Some("r".into());
        g.beats.get_mut("r").unwrap().scene = Some(Default::default());
        g.beats.get_mut("r").unwrap().next = ask(
            ("Look at the rope", "You find a torn sleeve."),
            ("Call out", "Nobody answers."),
            "Ruth climbs aboard.",
        );
        put(&mut g, "a", Some(("r", 0)), "A yellow scrap comes loose.");
        g.beats.get_mut("a").unwrap().back = Some("r".into());
        let hop = |b: &str, e: usize| Hop {
            beat: b.into(),
            exit: Some(e),
        };
        let lim = Limits::default();
        let mut path = vec![hop("r", 0), hop("a", 0)];
        let (_, user) = parts(&g, &path, None, &lim);
        assert!(user.contains("The rope is fresh.") && user.contains("Ruth climbs aboard."));
        assert!(user.contains("You find a torn sleeve.") && user.contains("Nobody answers."));
        assert!(
            !user.contains("yellow scrap") && !user.contains("held at a"),
            "{user}"
        );
        assert!(!user.contains("The player chose:"), "{user}");
        // It has a picture of its own: every reader comes with another one on screen.
        assert!(allow(&g, &path, &lim).must_show);
        // On that way itself: all of it.
        let (_, user) = parts(&g, &path[..1], None, &lim);
        assert!(user.contains("The player chose: Look at the rope"));
        // Another decision later, then the first pick matters again: what came of it then.
        put(&mut g, "m", Some(("a", 0)), "Ruth is on the deck.");
        g.beats.get_mut("m").unwrap().next =
            ask(("Stay", "She waits."), ("Leave", "She nods."), "It rains.");
        put(&mut g, "b", Some(("m", 0)), "She says nothing.");
        g.beats.get_mut("b").unwrap().back = Some("m".into());
        put(&mut g, "d", Some(("b", 0)), "Rain on the hatch.");
        path.extend([hop("m", 0), hop("b", 0), hop("d", 0)]);
        assert!(parts(&g, &path, None, &lim).1.contains("USED UP"));
        assert_eq!(
            allow(&g, &path, &lim).depends,
            vec![(
                "r".to_string(),
                vec!["Look at the rope".to_string(), "Call out".to_string()]
            )]
        );
        g.beats.get_mut("d").unwrap().next = Next::Depends {
            on: "r".into(),
            ways: vec!["Look at the rope".into(), "Call out".into()],
            meets: "The hatch opens.".into(),
            so: vec!["Ruth sees the scrap.".into(), "Ruth heard you.".into()],
        };
        let (_, user) = parts(&g, &path, None, &lim);
        assert!(
            user.contains("BACK THEN") && user.contains("yellow scrap"),
            "{user}"
        );
        assert!(user.contains("Ruth sees the scrap.") && !user.contains("Ruth heard you."));
        assert!(!user.contains("She says nothing."));
        // No looking back, deciding or ending a scene while on a way.
        let a = allow(&g, &path, &lim);
        assert!(a.back && a.depends.is_empty() && !a.choices && !a.end_scene);
    }

    #[test]
    fn ways_through_a_scene_are_offered_the_next_scenes_others_went_on_to() {
        // r opens a scene; c offers two ways; each way ends the scene. Way 0 went on to
        // n (a new scene); way 1 just ended it.
        let mut g = Graph::default();
        let put = |g: &mut Graph, id: &str, from: Option<(&str, usize)>| {
            let mut b = beat(id, &["The tide turns."], Show::Keep);
            b.origin = from.map(|(f, exit)| (f.into(), 0, exit));
            g.beats.insert(id.into(), b);
            if let Some((f, exit)) = from {
                g.apply(crate::model::Record::Edge(crate::model::Edge {
                    from: f.into(),
                    epoch: 0,
                    exit,
                    to: id.into(),
                }));
            }
        };
        put(&mut g, "r", None);
        g.root = Some("r".into());
        g.beats.get_mut("r").unwrap().scene = Some(Default::default());
        put(&mut g, "c", Some(("r", 0)));
        g.beats.get_mut("c").unwrap().next = Next::Choices {
            choices: ["Left", "Right"]
                .map(|l| crate::model::Choice {
                    label: l.into(),
                    likely: None,
                    own: false,
                    lasting: Some(false),
                    way: None,
                })
                .to_vec(),
            meets: None,
        };
        put(&mut g, "a", Some(("c", 0)));
        put(&mut g, "s", Some(("c", 1)));
        put(&mut g, "n", Some(("a", 0)));
        g.beats.get_mut("a").unwrap().ends_scene = true;
        g.beats.get_mut("s").unwrap().ends_scene = true;
        g.beats.get_mut("n").unwrap().scene = Some(Default::default());
        let hop = |b: &str, e: Option<usize>| Hop {
            beat: b.into(),
            exit: e,
        };
        let way1 = vec![hop("r", Some(0)), hop("c", Some(1)), hop("s", None)];
        assert_eq!(next_scenes(&g, &way1, "s"), vec!["n".to_string()]);
        // Writing the end of way 1 (through c): the same.
        assert_eq!(next_scenes(&g, &way1[..2], "new"), vec!["n".to_string()]);
        let mark = |g: &mut Graph, exit: usize| {
            if let Next::Choices { choices, .. } = &mut g.beats.get_mut("c").unwrap().next {
                choices[exit].lasting = Some(true);
            }
        };
        // Either way lasting: two stories, each its own next scene.
        for exit in [0, 1] {
            let mut lasting = g.clone();
            mark(&mut lasting, exit);
            assert!(next_scenes(&lasting, &way1, "s").is_empty());
        }
        // Another scene's end doesn't count.
        let mut other = g.clone();
        other.beats.get_mut("c").unwrap().scene = Some(Default::default());
        let way = vec![hop("r", Some(0)), hop("c", Some(1)), hop("s", None)];
        assert_eq!(next_scenes(&other, &way, "s"), vec!["n".to_string()]);
        other.beats.get_mut("s").unwrap().scene = Some(Default::default());
        assert!(next_scenes(&other, &way, "s").is_empty());
    }

    #[test]
    fn a_young_story_cant_end() {
        let (mut g, path) = story();
        let lim = Limits::default();
        let a = allow(&g, &path, &lim);
        assert!(!a.end, "beat 31 of a story that can end from beat 40");
        assert!(
            !crate::contract::schema_with(&a)
                .to_string()
                .contains("\"properties\":{\"end\"")
        );
        g.apply(crate::model::Record::Settings(crate::model::SettingsRev {
            rev: "s0".into(),
            anchor: None,
            settings: crate::model::Settings {
                story: crate::model::StorySettings {
                    min_beats: 20,
                    ..Default::default()
                },
                ..Default::default()
            },
            at: 0,
        }));
        let a = allow(&g, &path, &lim);
        assert!(a.end);
        assert!(
            crate::contract::schema_with(&a)
                .to_string()
                .contains("\"properties\":{\"end\"")
        );
    }

    #[test]
    fn pictures_are_spaced_and_a_blank_screen_must_paint() {
        let (mut g, mut path) = story();
        let lim = Limits::default();
        assert!(allow(&g, &path, &lim).new_media);
        // The author asks for at least 2 beats between new pictures (the default is no
        // limit: the guidance handles spacing), and no most.
        g.apply(crate::model::Record::Settings(crate::model::SettingsRev {
            rev: "s1".into(),
            anchor: None,
            settings: crate::model::Settings {
                story: crate::model::StorySettings {
                    picture_gap: 2,
                    picture_max: 0,
                    ..Default::default()
                },
                ..Default::default()
            },
            at: 0,
        }));
        // A new picture one beat back: not another yet.
        g.media
            .insert("mn".into(), media("mn", "The lamp room", &[], 9));
        g.beats.insert(
            "bn".into(),
            beat("bn", &["Up the stairs."], Show::New { media: "mn".into() }),
        );
        path.push(Hop {
            beat: "bn".into(),
            exit: None,
        });
        assert!(!allow(&g, &path, &lim).new_media);
        for i in 0..2 {
            let id = format!("bk{i}");
            g.beats
                .insert(id.clone(), beat(&id, &["The lamp turns."], Show::Keep));
            path.push(Hop {
                beat: id,
                exit: None,
            });
        }
        assert!(allow(&g, &path, &lim).new_media);
        // References: painted images only.
        let a = allow(&g, &path, &lim);
        assert!(a.refs.as_ref().unwrap().contains(&"mn".to_string()));
        g.media.get_mut("mn").unwrap().status = MediaStatus::Requested;
        let a = allow(&g, &path, &lim);
        assert!(!a.refs.as_ref().unwrap().contains(&"mn".to_string()));
        assert!(!a.reuse.as_ref().unwrap().contains(&"mn".to_string()));
        let blank = allow(&Graph::default(), &[], &lim);
        assert!(blank.new_media && blank.must_show);
    }
}
