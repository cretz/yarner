//! Building what the LLM sees for one generation, and answering its tool calls.
//!
//! Ordered for KV-cache prefix reuse: the system message (engine prompt, story prompts,
//! objects) changes rarely; the user message (summaries, state, pictures, recent beats)
//! changes every beat.

use std::collections::HashSet;
use std::fmt::Write;

use serde_json::{Value, json};

use crate::backend::Message;
use crate::contract::ENGINE_PROMPT;
use crate::model::{
    DEFAULT_MEDIA_GUIDE, Graph, Hop, MEDIA_PROMPT, MediaStatus, Next, OUTLINE_PROMPT,
    PICTURE_PROMPT, Resolver, STEER_PROMPT, STORY_PROMPT, STYLE_PROMPT, ScenePlan, Scope,
};
use crate::model::{Show, scene_start, sheet_dated};
use crate::script::{self, Bounds, Drafted, Due, Spot};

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
            summaries: 8,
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
        if let Some((ask, notes)) = b.arc_chat.as_deref() {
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

/// Does the beat after `parent` open a scene: the first beat, or the one after a scene
/// ended.
pub fn scene_opens(graph: &Graph, parent: &[Hop]) -> bool {
    parent
        .last()
        .is_none_or(|h| graph.beats.get(&h.beat).is_some_and(|b| b.ends_scene))
}

/// The bigger story as last written on the path.
pub fn arc_at<'a>(graph: &'a Graph, parent: &[Hop]) -> Option<&'a str> {
    parent
        .iter()
        .rev()
        .find_map(|h| graph.beats.get(&h.beat)?.arc.as_deref())
}

/// How the storyteller's notes are used.
const NOTES_RULE: &str = "The player hasn't read them. Never tell them outright; let what happens, what people say and what they avoid lead there, piece by piece. The notes say \"the player\"; the story's lines say \"you\" (unless the author wants it otherwise), and when they speak, \"speaker\" is their name.";

/// The bigger story as given with a beat's turn.
pub fn arc_section(arc: &str) -> String {
    format!(
        "# THE BIGGER STORY (your own notes. {NOTES_RULE})\n{}\n\n",
        arc.trim()
    )
}

/// What the storyteller's private notes hold: written for the first time, and again.
const NOTES_FIRST: &str = "What is really going on (100 to 250 words, private, the player never sees it), in definite facts (names, what happened, when, why), not possibilities. Begin with \"Not this:\", naming the version everyone would write, and then write a different one: more personal and harder to guess, that these people in this place would really do. Stay in the author's world, genre and tone (a grounded story has a down-to-earth answer: people, money, love, fear, an accident). What each one wants and hides; what the player is up against and what it costs; the few big turns to come, each changing what the player thinks they know; two or three quite different ways it could end, depending on what the player does.\n\n";
const NOTES_AGAIN: &str = "The notes again as they stand now, whole (100 to 250 words). What the player has come across stays as it is; the rest may change if what the player did makes something better possible. What is really going on, and what each one wants and hides now; what the player knows and wrongly believes; what is planted and not yet paid off; the turns still to come, the endings still open and how near they are.\n\n";

/// How the story's outline is written. (What a pick changes stands in the scene where it
/// comes back: with the scene it leads to beside each option, every option got scenes of its
/// own, 35 of them. 2026-12-26, a real run.)
const OUTLINE: &str = "It is laid out like this (in [ ] is what to write there, never those words):\n\
To come: [every event the author's Story asks for that is still to come, in their order, none left out]\n\
1. [title]\n\
   For: [everyone; or, once the story has split for good, those who did what]\n\
   From the Story: [which of the things the author asks for happens in it, in their words; none, if none does]\n\
   From before: [which earlier choice comes back in it, and what goes differently here for those who did the one thing and those who did the other; none, if none does]\n\
   Opens on: [what someone is doing to someone at that very moment, everyone already there and it already going wrong]\n\
   Happens: [who does what to whom because of it, in one to three sentences]\n\
   Choice: [what someone does or what happens that forces the player to decide between two different things, now, with something to lose whichever way]\n\
   > [one thing to do]: [what happens because of it, that no other option brings, and what it costs]\n\
   > [another thing to do]: [what happens because of that]\n\
   Meet: [where everyone is again, whichever they did]\n\
   Ends: [who does what, or what happens to whom, last of all and for everyone, that can't be undone and brings on the next scene]\n\
Choice, its options and Meet only where there is one. The author's Story is what it is made of: every event they ask for that is still to come has its place in a scene, in their order. The first scene begins with something going wrong, not with anyone arriving or looking around. Each scene ends somewhere the one before couldn't have, and one that could be left out without changing the rest isn't in it. Now and then the story really splits for good, at a choice that can never be taken back: then each way has scenes of its own, to an ending of its own. The scenes about to come are definite; those far off can be looser. The last scene is the end: what the player was up against is settled, and the question that kept them reading is answered; how it ends goes by what they did. How many scenes, choices and endings there are is yours to judge.\n\n";

/// What an outline kept getting wrong (said last, where it's kept to: the things asked for
/// each on one option's way, so that most players never came to them; scenes that ended on
/// a thought. 2026-12-26, real runs).
const OUTLINE_LAST: &str = "No scene opens with anyone arriving, looking around, waiting or finding a place empty, and least of all the first: how they came there is a word in passing, if anything. The scenes are one road: whichever option a player takes, the next scene in the list is what they play next (but where the story has split for good). So everything under \"To come:\" is in a scene for everyone, and nothing the author asks for is ever on one option's way alone, or something a player can miss: what they did changes how it goes, not whether it comes. Every option, and everything under \"Ends:\", is something done or something that happens, plain to see; never a thing felt, realised or understood, a question to ask or a tone to take. A choice is never how to go about something, only which of two things to do.\n";

/// What the author asked for, and how far it has come.
fn asked_section(u: &mut String, graph: &Graph, parent: &[Hop]) {
    if let Some(a) = asked_at(graph, parent) {
        u.push_str("# WHAT THE AUTHOR ASKED FOR, as you last had it\n");
        for x in a {
            let when = match x.when {
                script::When::Now => "in the scene just played",
                script::When::Later => "still to come",
                script::When::Done => "done",
            };
            let _ = writeln!(u, "- {} ({when})", x.what.trim());
        }
        u.push('\n');
    }
}

/// What earlier picks left that is still open.
fn picks_section(u: &mut String, graph: &Graph, bounds: &Bounds) {
    if bounds.picks.is_empty() {
        return;
    }
    u.push_str("# WHAT THE PLAYER PICKED BEFORE (each player made one of each; what it left is still open)\n");
    for (n, (on, _)) in bounds.picks.iter().enumerate() {
        let _ = writeln!(u, "- PICK {}:", n + 1);
        for (label, told, leaves) in script::options(graph, on) {
            let _ = writeln!(u, "  \"{label}\": {told}");
            if !leaves.is_empty() {
                let _ = writeln!(u, "    It left: {leaves}");
            }
        }
    }
    u.push('\n');
}

/// The turn that outlines the whole story from after `parent` to its end, before the scene
/// that comes is written (`script::outline_due`).
pub fn outline_turn(graph: &Graph, parent: &[Hop], bounds: &Bounds, base: &str) -> String {
    let mut u = base.trim_end().to_string();
    u.push_str("\n\n");
    picks_section(&mut u, graph, bounds);
    asked_section(&mut u, graph, parent);
    let notes = arc_at(graph, parent);
    if let Some(a) = notes {
        let _ = writeln!(
            u,
            "Your private notes on the whole story so far:\n{}\n",
            a.trim()
        );
    }
    if let Some(o) = script::outline_at(graph, parent) {
        let _ = writeln!(
            u,
            "# THE OUTLINE UNTIL NOW (the author has asked for something new since, or wants the story to go on past its end: keep only what still serves that)\n{}\n",
            o.trim_end()
        );
    }
    u.push_str("This reply is no beat and no JSON: it is your private plan of the whole story, in plain text, with no markdown. The player never sees it. Write these parts, in this order, each under its name in capitals on a line of its own.\n\nBIGGER STORY\n");
    u.push_str(if notes.is_none() {
        NOTES_FIRST
    } else {
        NOTES_AGAIN
    });
    u.push_str("OUTLINE\n");
    u.push_str(if parent.is_empty() {
        "The whole story, from its first scene to its end, scene by scene. "
    } else {
        "The rest of the story, from what comes next to its end, scene by scene. What has been played stays as it is and isn't in it. "
    });
    u.push_str(OUTLINE);
    if bounds.so_far < bounds.min_beats {
        let _ = writeln!(
            u,
            "The author wants the story to run at least {} moments (a moment is one screen: a picture and four to six lines); {} have been. That comes from more scenes, each with an event of its own, never from longer ones: a scene is over as soon as what it is for has happened.\n",
            bounds.min_beats, bounds.so_far
        );
    }
    u.push_str(OUTLINE_LAST);
    u
}

/// The turn that writes what the next beats are played from (`due`), after `chat`'s own
/// (all the storyteller has to go on). `drafted`: the story as just outlined for it.
/// `base`: that turn; none when this one follows the outline's own, which had it all.
pub fn script_turn(
    graph: &Graph,
    parent: &[Hop],
    due: &Due,
    bounds: &Bounds,
    drafted: Option<&Drafted>,
    base: Option<&str>,
) -> String {
    let mut u = String::new();
    if let Some(b) = base {
        u.push_str(b.trim_end());
        u.push_str("\n\n");
    }
    if let Due::Way(f) = due {
        way_turn(&mut u, graph, parent, f);
        return u;
    }
    let first = arc_at(graph, parent).is_none();
    // What the ways that just met (or this one, with a scene of its own) brought.
    let open = crate::model::forks(graph, parent).0;
    if let Some(f) = parent
        .last()
        .and_then(|h| graph.beats.get(&h.beat)?.back.as_ref())
    {
        u.push_str("# EVERY PLAYER COMES TO THIS SCENE, EACH FROM THEIR OWN PICK\n");
        for (label, told, _) in script::options(graph, f) {
            let _ = writeln!(u, "- \"{label}\": {told}");
        }
        if let Some(crate::model::Next::Choices { meets: Some(m), .. }) =
            graph.beats.get(f).map(|b| &b.next)
        {
            let _ = writeln!(u, "Now they are all here: {m}");
        }
        u.push_str("All of that has been played: it isn't told again, and the player isn't asked it again. The scene goes on from after it, the same for everyone.\n\n");
    } else if let Some(f) = open.last() {
        let mine = script::options(graph, &f.beat);
        let mine = mine.get(f.exit).map(|o| o.0.as_str()).unwrap_or("");
        let _ = writeln!(
            u,
            "# ONLY FOR THOSE WHO PICKED \"{mine}\"\nThis scene is theirs alone: the others never see it. When it is over, everyone goes on to the same scene again.\n"
        );
    }
    if base.is_some() {
        picks_section(&mut u, graph, bounds);
        asked_section(&mut u, graph, parent);
    } else {
        u.push_str("Now the scene that comes, as that outline has it.\n");
    }
    u.push_str("This reply is no beat and no JSON: it is the plan of what comes, in plain text, with no markdown. Work it out properly and write it out in full.\n\n");
    if base.is_some()
        && let Some(a) = drafted
            .and_then(|d| d.notes.as_deref())
            .or_else(|| arc_at(graph, parent))
    {
        let _ = writeln!(
            u,
            "Your private notes on the whole story so far:\n{}\n",
            a.trim()
        );
    }
    if base.is_some()
        && let Some(o) = drafted
            .map(|d| d.outline.as_str())
            .or_else(|| script::outline_at(graph, parent))
    {
        let _ = writeln!(
            u,
            "# THE OUTLINE (your own private plan of the whole story to its end; the player never sees it)\n{}\n",
            o.trim_end()
        );
        let played = script::played_since(graph, parent);
        if drafted.is_none() && !played.is_empty() {
            let _ = writeln!(u, "Its scenes played already: {}.\n", played.join("; "));
        }
    }
    u.push_str("Write these parts, in this order, each under its name in capitals on a line of its own.\n\n");
    // (Both just written, when the story was outlined for this scene.)
    if drafted.is_none() {
        u.push_str("BIGGER STORY\n");
        u.push_str(if first { NOTES_FIRST } else { NOTES_AGAIN });
        u.push_str("OUTLINE\nDoes what is left of the outline still fit what has been played and what the player picked? Then write only: as it was. If not, write what is left of it again, from the scene that comes now to the end, so that what the player did has its consequences in it. ");
        u.push_str(OUTLINE.trim_end());
        u.push(' ');
        u.push_str(OUTLINE_LAST);
        u.push('\n');
    }
    u.push_str("ASKED\nEvery single thing the author's Story asks for, from its first sentence to its last: each event, person, place, turn, kind of moment and rule, one to a line, in their words, and whether it is done (already in the story), now (in this scene; also a rule that always holds) or later (still to come). None left out, and nothing added: only what the author themselves wrote under \"Story\" in the setup, never what you came up with (your notes, the outline's scenes, options and endings aren't asked for by anyone). The author's order counts.\n- the first thing asked for: now\n\
- the next: later\n\
- and so on: later\n\n");
    match due {
        Due::Rest => {
            if let Some(s) = script::spot(graph, parent) {
                let _ = writeln!(
                    u,
                    "\nThe scene is under way, and the author has said something new (their latest direction). It was going to go on like this:\n{}Write the rest of the scene again so that it does what they want, now, not after what was planned: only what still serves it stays, and the scene ends as soon as it has happened.\n",
                    script::outline(&s.script.moments[s.at[0]..])
                );
            } else {
                u.push_str("\nThe scene is under way: write the rest of it, from right after the last beat until it's over.\n");
            }
        }
        _ => u.push_str("SCENE\nThe scene that comes now, at another time or place than the last: the outline's next. What the author asked for is what the story is made of: the scene plays out the next of it that is still to come (which is then \"now\", not \"later\"), and as much more of it as belongs in one scene; or, only if none of it can come yet, what has to happen first. The story moves fast: nothing is saved up for later that could happen now, and the time and travel between events are skipped.\nTitle: a few words\nWhere: the place and time\nWho: names, with commas\nPoint: what goes wrong or changes for someone in it (never atmosphere or an arrival)\nEnds: the event it ends on: what someone does or what happens that can't be undone (never only something felt, realised or suspected), and brings on the next scene. The SCRIPT heads straight for it, and is over when it has happened\n\n"),
    }
    u.push_str(MOMENTS);
    if !bounds.picks.is_empty() {
        u.push_str("What the player did before has to matter: people act on it, things go another way because of it. Where an earlier pick changes what happens (the outline's \"From before\" for this scene, and wherever else it would), it stands in the SCRIPT at that spot, with its number and every one of its options, like this:\nPICK 1: [the screen everyone sees before it goes different ways]\n> [each option of that earlier choice, as it is worded above]\n* [a screen only those who picked it get, as full as the others: an event, not a mood (someone helps or refuses, a thing they have or lost, a way open or shut)]\nEND PICK\nNobody is asked; they are simply living with it.\n\nEARLIER PICKS\nFor each numbered pick above: now (it stands in the SCRIPT you just wrote, as PICK and its number), later (in a later scene), or done (nothing more will come of it: only when it was small, or has come back already)? Don't leave them waiting.\n- PICK 1: later\n\n");
    }
    if bounds.may_end {
        if bounds.so_far < bounds.min_beats {
            let _ = writeln!(
                u,
                "The author wants the story to run at least {} moments; {} have been. It can't end before that. Get there with more scenes, never with a longer or slower one (this scene is over as soon as its event has happened): if what is left of the outline would be over sooner, more happens in it (what the player did brings new trouble, new people, bigger turns).\n",
                bounds.min_beats, bounds.so_far
            );
        }
        u.push_str("STORY ENDS: yes or no\nYes only when this is the story's last scene: everything the author asked for is done or in it, no pick is left for later, and the question that kept the player reading is answered. If its last moment is a choice, each way is an ending of its own.\n");
    }
    // (Last: what's asked for at the very end is what's kept to.)
    u.push_str("\nEvery moment in the SCRIPT, from the very first, is someone doing or saying something to someone, and something is different after it. One that is only arriving, looking, noticing, waiting, weather or mood is left out: the next one comes in its place.\n");
    if bounds.choice_max > 0 {
        let _ = writeln!(
            u,
            "\nThe author wants the player to decide something at least every {} moments. So the first CHOICE in this SCRIPT is its moment {} or sooner, and there's another whenever it would be longer than that until the next.",
            bounds.choice_max,
            bounds.choice_max.saturating_sub(bounds.since_choice).max(1)
        );
    }
    u
}

/// How a scene is written out.
const MOMENTS: &str = "SCRIPT\n\
The scene, played out from its first moment to its last. Each moment is one screen of the story: a picture and a few short lines. On a line of its own that starts with \"* \", in two or three full sentences: what happens, who does what to whom, what is said about what, and what is different after it. An exchange of several lines is one moment; one line of talk, one gesture, a look or the weather is none. Every moment gives the player something new: a fact, an object, a lie caught, a door shut, someone's move. Nothing happens twice, nobody waits, no one asks again what was just answered. The first moment is in the middle of something going wrong, not the player arriving; the last leaves things changed for good. Cut straight from one event to the next, and let each go further than the one before: more is known, more is at stake, less can be taken back. Get to the decision fast: only what the player needs to know to care about it comes before it. As many moments as the scene has events, each played out in full and none stretched over two: that's yours to judge.\n\
Where the player decides something, it is laid out like this (in [ ] is what to write there, never those words):\n\
* [a name] [does or says something to someone: the scene's event itself, already happening, in two or three sentences: how it's taken, what is said and answered, what the player knows, has or has lost by the end of it]\n\
(another screen here only for another event, without which the choice makes no sense)\n\
CHOICE: [the screen that brings the player to it: someone or something forces it, now; not a question]\n\
Meet: [where everyone is again when the ways are over, whichever they took: the place, the time, who is there and what has happened by then for all of them; every way below is written to come out there]\n\
> [the first option: short, whole, in the player's voice]\n\
* [the first screen of this way: what happens because of it and only then, in two or three sentences, names and all]\n\
* [the second screen of this way, as full: another place, or other people, or something no other option would have shown]\n\
* [the third, as full: what someone does for or against them]\n\
* [the fourth, as full: what they do about it]\n\
* [the last of this way, as full: the event that settles it, one way or the other, and gets the player to where all meet]\n\
Leaves: [what stays of it for later scenes, as a fact: what someone knows or feels about the player now, what the player has, lost, promised or broke]\n\
Then: together\n\
> [the second option]\n\
* [the first screen of that way, and only of that one]\n\
* [the second, as full]\n\
* [the third, as full]\n\
* [the fourth, as full]\n\
* [the last of that way: it comes out differently, and gets them there too]\n\
Leaves: [what stays of that one]\n\
Then: together\n\
END CHOICE\n\
* [what happens next, there where they all meet, as full: someone makes a move or something breaks in, told plainly]\n\
There are 2 to 4 options. What the author asked for comes to every player, so it is never on one option's way alone: the options are about how the player meets it and what they make of it. Each is a different thing to do (not a tone to answer in), with its own gain and cost, that a player could honestly hesitate between; never two ways to say the same, or a step they'd take anyway. How far each one goes is yours to judge: a small choice may open a moment or two, a real decision a whole stretch of story that is no other option's, where people do what they would not have done otherwise, it leads to other places, people and things, and it comes out differently; not the same events in other words. There may be a smaller CHOICE inside it, with its own END CHOICE.\n\
The moments after END CHOICE are read by everyone: things that would have come anyway, and that fit every option (events, never a closing mood). Often a real decision is best as the last thing in the scene, with nothing after END CHOICE: then each option is its own rest of the scene, and everyone meets again in the next.\n\
\"Then:\" is \"together\" (it goes on with everyone else's), \"own scene\" (a whole scene of its own comes first; only when the choice is the last thing in the scene) or \"apart\" (the story can never come back from this; rare).\n\n";

/// The reader picked something of their own (or a story from before scripts): the way
/// out of the choice `fork`.
fn way_turn(u: &mut String, graph: &Graph, parent: &[Hop], fork: &str) {
    let open = crate::model::forks(graph, parent).0;
    let f = open.iter().rev().find(|f| f.beat == fork);
    let all = script::options(graph, fork);
    let mine = f
        .and_then(|f| all.get(f.exit))
        .map(|o| o.0.clone())
        .unwrap_or_default();
    // Under way already, and going another way from here (see `script::due`).
    let rest = parent
        .last()
        .is_some_and(|h| h.beat != fork)
        .then(|| script::spot(graph, parent))
        .flatten()
        .map(|s| script::left(&s.script, &s.at));
    let _ = match rest {
        Some(rest) => writeln!(
            u,
            "Don't write a beat yet. The player chose \"{mine}\", and some of what comes of it has been played. The author has said something new since (their latest direction). It was going to go on like this:\n{rest}Write only the rest of it again, from right after the last beat, so that it does what they want, now, in as few moments as that takes. The other options, for comparison:"
        ),
        None => writeln!(
            u,
            "Don't write a beat yet. The player chose \"{mine}\", and what comes of it isn't worked out yet. The other options, for comparison:"
        ),
    };
    for (label, told, _) in all.iter().filter(|o| o.0 != mine) {
        let _ = writeln!(u, "- \"{label}\": {told}");
    }
    let _ = write!(
        u,
        "\nThis reply is no beat and no JSON: write what comes of \"{mine}\", in plain text, laid out like this:\nSCRIPT\n* what happens because of it, and only then\n* what happens next\nLeaves: what stays of it for later scenes, as a fact: what someone knows or feels about the player now, what they have, lost, promised or broke\nEach moment is one screen of the story, on a line of its own that starts with \"* \": a sentence or two on exactly what happens and what is different after it, who does or says what. Take the player at their word: what they set out to do is tried, and it has a price. A small thing takes one or two moments; a real decision 4 to 8.\nAfterwards everyone goes on to this, so don't write it, and leave things so that it can come: {}\n",
        f.map(|f| f.meets.as_str())
            .filter(|m| !m.is_empty())
            .unwrap_or("the next scene"),
    );
}

/// What the author asked for, as the storyteller last had it on this path.
fn asked_at<'a>(graph: &'a Graph, parent: &[Hop]) -> Option<&'a [script::Asked]> {
    parent.iter().rev().find_map(|h| {
        let s = graph.beats.get(&h.beat)?.script.as_ref()?;
        (!s.asked.is_empty()).then_some(&s.asked[..])
    })
}

/// The scene the next beat is in, and its own moment of it (`spot`).
fn moment_section(graph: &Graph, parent: &[Hop], spot: &Spot, opens: Option<&ScenePlan>) -> String {
    let mut out = String::new();
    let plan = opens.or_else(|| {
        scene_start(graph, parent).and_then(|i| graph.beats.get(&parent[i].beat)?.scene.as_ref())
    });
    if let Some(p) = plan {
        let _ = writeln!(
            out,
            "# THIS SCENE: {}. Where: {}. Who: {}. Point: {}",
            p.title.trim(),
            p.place.trim(),
            p.who.join(", "),
            p.point.trim()
        );
    }
    if opens.is_some() {
        out.push_str("This beat opens the scene, at a new time or place: \"state\" brings the sheet up to it (how everyone in it looks and is now), clearing what no longer holds.\n");
    }
    let last = parent.last().and_then(|h| graph.beats.get(&h.beat));
    let open = crate::model::forks(graph, parent).0;
    if let Some(f) = last
        .and_then(|b| b.back.as_ref())
        .filter(|_| opens.is_none())
    {
        out.push_str("# THE WAYS MEET HERE\nEach player has just read what came of their own pick (you don't see it here):\n");
        for (label, told, _) in script::options(graph, f) {
            let _ = writeln!(out, "- \"{label}\": {told}");
        }
        out.push_str("From here everyone reads the same again. Open a little later than the choice; it follows from every one of these: mention nothing that only one of them brought, and never that it could have gone another way.\n");
    }
    if let Some(f) = open.last() {
        let o = script::options(graph, &f.beat);
        let mine = o.get(f.exit).map(|o| o.0.as_str()).unwrap_or("");
        let just = last.is_some_and(|b| b.id == f.beat);
        if let Some(Next::Depends { on, .. }) = graph.beats.get(&f.beat).map(|b| &b.next) {
            let _ = writeln!(
                out,
                "# ONLY FOR THOSE WHO PICKED \"{mine}\" BACK THEN\nWhat they did then comes back now."
            );
            if just {
                out.push_str("What these players read after that pick:\n");
                for h in crate::model::way_taken(graph, parent, on).iter().take(4) {
                    for l in graph.beats.get(&h.beat).iter().flat_map(|b| &b.lines) {
                        let _ = writeln!(out, "  {}", line_text(&l.speaker, &l.text));
                    }
                }
            }
        } else {
            let _ = writeln!(
                out,
                "# ONLY FOR THOSE WHO PICKED \"{mine}\"{}",
                if just {
                    "\nThey just did: what they chose is done now, in this beat's first lines."
                } else {
                    ""
                }
            );
        }
    }
    let m = spot.moment();
    let _ = writeln!(out, "# THIS BEAT\n{}", m.happens.trim());
    if m.on.is_none() && !m.ways.is_empty() {
        let labels: Vec<String> = m.ways.iter().map(|w| format!("\"{}\"", w.label)).collect();
        let _ = writeln!(
            out,
            "It ends where the player has to decide: {}. They are shown these right after your last line, so don't list or answer them; by then the player has seen what each would mean and what it could cost.",
            labels.join(" / ")
        );
    } else {
        let o = script::outcome(graph, parent, &spot.script, &spot.at);
        if let Some(t) = &o.then {
            let _ = writeln!(
                out,
                "What comes after it (not yet: stop before it): {}",
                t.trim()
            );
        } else if o.ends_story {
            out.push_str(
                "With this beat the story is over: end it on something the player will remember.\n",
            );
        } else if o.ends_scene {
            out.push_str("The scene ends with this beat.\n");
        }
    }
    out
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
                "# NEW PICTURES (ids you can pass as refs)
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
        u.push_str("# PICTURES THAT MAY HELP AS REFS NOW\n");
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
    if let Some(s) = playable(graph, parent) {
        u.push_str(&ask_beat(graph, parent, target, &s, None));
    }
    u
}

/// The next beat's moment, when nothing has to be written before it.
fn playable(graph: &Graph, parent: &[Hop]) -> Option<Spot> {
    if script::due(graph, parent).is_some() {
        return None;
    }
    script::spot(graph, parent)
}

/// What every turn ends on: the beat's moment, reminders, directions, and the ask.
pub fn ask_beat(
    graph: &Graph,
    parent: &[Hop],
    target: Option<&str>,
    spot: &Spot,
    opens: Option<&ScenePlan>,
) -> String {
    let mut u = String::new();
    u.push_str(&pacing(graph, parent));
    u.push_str(&moment_section(graph, parent, spot, opens));
    let again = allow(graph, parent, opens.is_some())
        .reuse
        .unwrap_or_default();
    if !again.is_empty() {
        u.push_str("# PICTURES YOU MAY SHOW AGAIN (\"reuse\"), each with the moment it was made for. Only when what it shows is still exactly so in this beat: the same people doing the same thing, looking the same. Once anyone has moved, done something or changed, it's in the past: make a new one.\n");
        for (m, then) in shown_in_scene(graph, parent) {
            if again.contains(&m.id) {
                let _ = writeln!(u, "- {} \"{}\": {then}", m.id, m.caption);
            }
        }
    }
    let mut said = vec![];
    if let Some(t) = target {
        u.push_str("Write a fresh take on this beat (the previous take was rejected).\n");
        said.extend(here_direction(graph, t));
    }
    said.extend(next_direction(graph, parent));
    for p in said {
        let _ = writeln!(u, "Direction for this beat (from the author): {p}");
    }
    u.push_str(if parent.is_empty() {
        "Begin the story with this beat.\n"
    } else {
        "Write this beat.\n"
    });
    u.push_str("All of what it says happens, in this beat, and nothing past it. Narration tells only what is seen, heard, felt on the skin or done: it never sums up the mood, the stakes or the choice, and never describes again what an earlier beat did. Begin with someone doing or saying something, not with the weather or the surroundings (the picture shows those). When people are together they talk, and what the player learns, they learn from what someone says or does, not from the narration explaining it. The lines call the player \"you\" (unless the author wants it otherwise), never \"the player\" or by their job; when they speak, \"speaker\" is their name.\n");
    u
}

/// The ask for a beat right after its script was written in the same conversation (all it
/// goes on is just above).
pub fn after_script(
    graph: &Graph,
    parent: &[Hop],
    target: Option<&str>,
    spot: &Spot,
    opens: Option<&ScenePlan>,
) -> String {
    format!(
        "Your notes are yours alone. {NOTES_RULE}\n{}",
        ask_beat(graph, parent, target, spot, opens)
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
            && p.id != OUTLINE_PROMPT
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
    // Scene by scene, each under its title (what every player on this road has read).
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
            summaries.push(format!("{}:", t.trim()));
        }
        let moment = b
            .script
            .as_deref()
            .or_else(|| script::script_at(graph, seen, &h.beat))
            .and_then(|s| s.at(&b.moment))
            .map(|m| m.happens.trim());
        let told = moment.or(b.summary.as_deref().map(str::trim));
        if let Some(t) = told.filter(|t| !t.is_empty()) {
            if summaries.is_empty() {
                summaries.push(String::new());
            }
            let _ = write!(summaries.last_mut().expect("just added"), " {t}");
        }
    }
    // (The scene under way is told by its own beats, below.)
    summaries.retain(|s| !s.trim().is_empty());
    if !summaries.is_empty() {
        user.push_str("# STORY SO FAR\n");
        for s in &summaries[summaries.len().saturating_sub(lim.summaries)..] {
            let _ = writeln!(user, "- {s}");
        }
        user.push('\n');
    }

    // Where it's written again first, the new one goes with the turn instead.
    if !matches!(script::due(graph, parent), Some(Due::Scene | Due::Rest))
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
        user.push_str("# PICTURES YOU CAN USE AS REFS\n");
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

    if !parent.is_empty() {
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
    }
    if let Some(s) = playable(graph, parent) {
        user.push_str(&ask_beat(graph, parent, target, &s, None));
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

/// What the beat after `parent` may do (see [`crate::contract::Allow`]). `opens`: it opens
/// a scene.
pub fn allow(graph: &Graph, parent: &[Hop], opens: bool) -> crate::contract::Allow {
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
    let mut made: Vec<&crate::model::Media> = graph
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
    made.sort_by_key(|m| std::cmp::Reverse(m.at));
    // References are images (a video can be shown again, not drawn from).
    let refs: Vec<String> = made
        .iter()
        .filter(|m| m.kind == crate::model::MediaKind::Image)
        .take(200)
        .map(|m| m.id.clone())
        .collect();
    // The same picture too long (2026-11-21 alpha: told to, the model still kept one
    // picture for 10+ beats), and where ways meet (each reader comes with another picture
    // on screen): a new one. Not an old one again: the story had moved past it
    // (2026-12-25 alpha).
    let stale = settings.story.picture_max > 0
        && !blank
        && crate::model::screen_age(graph, parent) >= settings.story.picture_max as usize;
    let meets = parent
        .last()
        .and_then(|h| graph.beats.get(&h.beat))
        .is_some_and(|b| b.back.is_some());
    let change = stale || meets || opens;
    let new_media = new_media || meets || opens;
    let reuse = match change && new_media {
        true => vec![],
        false => shown_in_scene(graph, parent)
            .into_iter()
            .map(|(m, _)| m.id.clone())
            .filter(|id| !stale || on.is_none_or(|o| &o.id != id))
            .collect(),
    };
    let res = Resolver::new(graph, parent, None);
    let objects: Vec<_> = res
        .objects()
        .into_iter()
        .filter(|o| settings.story.narrator.as_deref() != Some(o.id.as_str()))
        .collect();
    let deliveries = voiced(graph, &settings, &objects);
    crate::contract::Allow {
        deliveries: (deliveries.len() > 1).then_some(deliveries),
        sounds: settings.story.sounds,
        new_media,
        // Never a black screen: the first beat paints a picture.
        must_show: blank || (change && (new_media || !reuse.is_empty())),
        reuse: Some(reuse),
        refs: Some(refs),
        // Not shortened after choices: every beat costs about the same to generate, so
        // a short beat is just less reading to cover the next one (2026-11-21 v7: stall
        // 35% -> 50% with 3-line reactions).
        max_lines: 6,
    }
}

/// The pictures this scene has shown on this way through it, latest first, each with what
/// was happening when it was made: the only ones that may be shown again. (Any picture of
/// the story could be, and ones the story had long moved past came back: 2026-12-25 alpha.)
fn shown_in_scene<'a>(graph: &'a Graph, parent: &[Hop]) -> Vec<(&'a crate::model::Media, String)> {
    // (What everyone who comes this way has seen.)
    let parent = &crate::model::road(graph, parent)[..];
    let from = scene_start(graph, parent).unwrap_or(0);
    let mut out: Vec<(&crate::model::Media, String)> = vec![];
    for (i, h) in parent.iter().enumerate().skip(from).rev() {
        let Some(b) = graph.beats.get(&h.beat) else {
            continue;
        };
        if let Show::Reuse { media } | Show::New { media } = &b.show
            && let Some(m) = graph.media.get(media)
            && m.status == MediaStatus::Ready
            && !out.iter().any(|(o, _)| o.id == m.id)
        {
            let made = m
                .beat
                .as_ref()
                .and_then(|b| graph.beats.get(b))
                .unwrap_or(b);
            let then = script::script_at(graph, &parent[..=i], &made.id)
                .and_then(|s| s.at(&made.moment))
                .map(|m| m.happens.trim().chars().take(200).collect())
                .unwrap_or_default();
            out.push((m, then));
        }
    }
    out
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
    // Past an ending the reader wanted more of: a new chapter, not an epilogue (2026-11-21
    // alpha: after "Keep going" the story stopped offering decisions).
    let kept = since(&|b| b.kept_going);
    if kept < n && kept < 3 {
        out.push_str(
            "The story had ended here, but the reader wants it to go on: this is a new chapter, not an epilogue.\n",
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
            outline: None,
            script: None,
            moment: vec![],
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
        // m0 (a painted picture) has been up for 29 beats: no "keep", and not m0 again.
        let a = allow(&g, &path, false);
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
        assert!(allow(&g, &path, false).must_show);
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
        assert!(!allow(&g, &path, false).must_show);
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
        assert!(!allow(&g, &path, false).must_show);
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
    fn pictures_are_spaced_and_a_blank_screen_must_paint() {
        let (mut g, mut path) = story();
        assert!(allow(&g, &path, false).new_media);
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
        assert!(!allow(&g, &path, false).new_media);
        for i in 0..2 {
            let id = format!("bk{i}");
            g.beats
                .insert(id.clone(), beat(&id, &["The lamp turns."], Show::Keep));
            path.push(Hop {
                beat: id,
                exit: None,
            });
        }
        assert!(allow(&g, &path, false).new_media);
        // References: painted images only.
        let a = allow(&g, &path, false);
        assert!(a.refs.as_ref().unwrap().contains(&"mn".to_string()));
        g.media.get_mut("mn").unwrap().status = MediaStatus::Requested;
        let a = allow(&g, &path, false);
        assert!(!a.refs.as_ref().unwrap().contains(&"mn".to_string()));
        assert!(!a.reuse.as_ref().unwrap().contains(&"mn".to_string()));
        let blank = allow(&Graph::default(), &[], true);
        assert!(blank.new_media && blank.must_show);
    }
}
