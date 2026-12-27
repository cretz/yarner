//! A scene's script: what happens in it, moment by moment, written by the storyteller
//! before the scene is played, like a label in a story script. Each moment is one beat.
//! A moment may end in a choice, each option with its own run of moments, or go by what
//! the player picked earlier. Where the ways out of a choice meet again follows from it:
//! at the moment after the choice, or, when the choice is the last thing in the scene,
//! in the next scene.
//!
//! The storyteller decides all of it. The code only keeps the place: which moment the
//! next beat is, and what comes when a run of moments is over.

use std::fmt::Write as _;

use serde::{Deserialize, Serialize};

use crate::model::{
    Beat, BeatId, Choice, Fork, Graph, Hop, Next, OUTLINE_PROMPT, PromptRev, Resolver,
    STEER_PROMPT, STORY_PROMPT, ScenePlan, forks, road,
};

/// Where the way out of a choice goes once its moments are over.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Then {
    /// On to what everyone goes on to.
    #[default]
    Together,
    /// A scene of its own first (only where the choice is the last thing in its scene).
    OwnScene,
    /// Its own way for good.
    Apart,
}

/// One option of a choice (or one earlier pick), and what comes of it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Way {
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub likely: Option<f32>,
    #[serde(default)]
    pub moments: Vec<Moment>,
    /// What stays of it for later scenes.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub leaves: String,
    #[serde(default)]
    pub then: Then,
}

/// One beat's worth of story.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Moment {
    pub happens: String,
    /// It ends in a choice (or, with `on`, goes by an earlier pick): one for each option.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ways: Vec<Way>,
    /// The earlier choice (its beat) whose pick decides which way it goes on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on: Option<BeatId>,
    /// Where everyone is again once its ways are over (said before they're written, so that
    /// each leads there).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub meets: String,
}

/// Where something stands that the story owes: asked for by the author, or left by a pick.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum When {
    Now,
    Later,
    /// Already in the story, or nothing more to come of it.
    Done,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Asked {
    pub what: String,
    pub when: When,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Owed {
    /// The choice (its beat).
    pub on: BeatId,
    pub when: When,
}

/// A scene from where it was written on (see the module).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Script {
    pub moments: Vec<Moment>,
    /// The story is over when the scene is.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub last: bool,
    /// Only the way out of this choice (its beat): the reader picked something of their
    /// own, which no script had.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub way_of: Option<BeatId>,
    /// (Of a way of its own.) What stays of it for later scenes.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub leaves: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub asked: Vec<Asked>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub picks: Vec<Owed>,
}

impl Script {
    /// The list of moments `at` is in.
    fn list(&self, at: &[usize]) -> Option<&[Moment]> {
        let mut list = &self.moments[..];
        let mut at = at;
        while let [i, w, rest @ ..] = at {
            if rest.is_empty() {
                return None;
            }
            list = &list.get(*i)?.ways.get(*w)?.moments;
            at = rest;
        }
        Some(list)
    }

    pub fn at(&self, at: &[usize]) -> Option<&Moment> {
        self.list(at)?.get(*at.last()?)
    }

    /// The way the moment `at` is on.
    fn way(&self, at: &[usize]) -> Option<&Way> {
        let [head @ .., w, _] = at else { return None };
        self.at(head)?.ways.get(*w)
    }
}

/// Where the next beat is in the scene's script.
#[derive(Clone, Debug, PartialEq)]
pub struct Spot {
    pub script: Script,
    pub at: Vec<usize>,
}

impl Spot {
    /// A moment on its own (nothing says where in a script it is).
    pub fn of(happens: String) -> Self {
        let moments = vec![Moment {
            happens,
            ..Moment::default()
        }];
        Self {
            script: Script {
                moments,
                ..Script::default()
            },
            at: vec![0],
        }
    }

    pub fn moment(&self) -> Moment {
        self.script.at(&self.at).cloned().unwrap_or_default()
    }
}

/// The script the last beat of `path` is from (scripts of ways that have met again don't
/// count).
fn script_of<'a>(graph: &'a Graph, path: &[Hop]) -> Option<(&'a Beat, &'a Script)> {
    road(graph, path).iter().rev().find_map(|h| {
        let b = graph.beats.get(&h.beat)?;
        Some((b, b.script.as_deref()?))
    })
}

/// The script `beat`, on `path`, is from.
pub fn script_at<'a>(graph: &'a Graph, path: &[Hop], beat: &str) -> Option<&'a Script> {
    let i = path.iter().rposition(|h| h.beat == beat)?;
    Some(script_of(graph, &path[..=i])?.1)
}

fn after(at: &[usize]) -> Vec<usize> {
    let mut at = at.to_vec();
    if let Some(i) = at.last_mut() {
        *i += 1;
    }
    at
}

/// The moment the beat after `parent` is. None: nothing written says (a scene opens, the
/// reader went a way of their own, a story from before scripts).
pub fn spot(graph: &Graph, parent: &[Hop]) -> Option<Spot> {
    let last = graph.beats.get(&parent.last()?.beat)?;
    if last.ends_scene || last.kept_going {
        return None;
    }
    let road = road(graph, parent);
    let hop = road.last()?;
    let b = graph.beats.get(&hop.beat)?;
    let (_, script) = script_of(graph, parent)?;
    let m = script.at(&b.moment)?;
    let at = if last.back.is_none() && !m.ways.is_empty() {
        [&b.moment[..], &[hop.exit?, 0]].concat()
    } else {
        after(&b.moment)
    };
    script.at(&at)?;
    Some(Spot {
        script: script.clone(),
        at,
    })
}

/// What has to be written before the beat after `parent` can be.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Due {
    /// A scene opens: its script.
    Scene,
    /// The way out of this choice (its beat).
    Way(BeatId),
    /// The scene goes on, but not as written: the rest of it.
    Rest,
}

pub fn due(graph: &Graph, parent: &[Hop]) -> Option<Due> {
    let Some(last) = parent.last().and_then(|h| graph.beats.get(&h.beat)) else {
        return Some(Due::Scene);
    };
    if last.ends_scene || last.kept_going {
        return Some(Due::Scene);
    }
    match spot(graph, parent) {
        None => Some(match forks(graph, parent).0.last() {
            Some(f) => Due::Way(f.beat.clone()),
            None => Due::Rest,
        }),
        Some(s) if redirected(graph, parent) => {
            if s.at.len() == 1 && s.script.way_of.is_none() {
                return Some(Due::Rest);
            }
            // On a way out of a choice: the rest of that way, and it still meets the others.
            // (One that goes somewhere of its own keeps to it; the direction goes with each
            // beat, and the scene after it is planned again.)
            let meets = s.script.way(&s.at).is_none_or(|w| w.then == Then::Together);
            let open = forks(graph, parent).0;
            open.last()
                .filter(|_| meets)
                .map(|f| Due::Way(f.beat.clone()))
        }
        _ => None,
    }
}

/// The outline after `parent`: the beat it was written before (none: never yet), and the
/// author's own when they have rewritten it since.
fn outlined<'a>(
    graph: &'a Graph,
    parent: &[Hop],
) -> (Option<(usize, &'a Beat)>, Option<&'a PromptRev>) {
    let made = road(graph, parent)
        .iter()
        .enumerate()
        .rev()
        .find_map(|(i, h)| {
            let b = graph.beats.get(&h.beat)?;
            b.outline.as_ref().map(|_| (i, b))
        });
    let own = Resolver::new(graph, parent, None)
        .prompt(OUTLINE_PROMPT)
        .map(|p| p.rev.clone());
    let own = graph
        .prompts
        .iter()
        .find(|p| Some(&p.rev) == own.as_ref())
        .filter(|p| !p.text.trim().is_empty())
        .filter(|p| made.is_none_or(|(_, b)| !b.used.contains(&p.rev)));
    (made, own)
}

/// The story's outline as it stands after `parent`.
pub fn outline_at<'a>(graph: &'a Graph, parent: &[Hop]) -> Option<&'a str> {
    let (made, own) = outlined(graph, parent);
    own.map(|p| p.text.as_str())
        .or_else(|| made?.1.outline.as_deref())
}

/// Scenes opened on `parent` since the outline was written, by title.
pub fn played_since(graph: &Graph, parent: &[Hop]) -> Vec<String> {
    let from = outlined(graph, parent).0.map_or(0, |(i, _)| i);
    road(graph, parent)[from..]
        .iter()
        .filter_map(|h| graph.beats.get(&h.beat)?.scene.as_ref())
        .map(|p| p.title.trim().to_string())
        .collect()
}

/// Does the story have to be outlined (again) before it goes on from `parent`: it never
/// was, the author has asked for something new since, or it has gone on past its end?
pub fn outline_due(graph: &Graph, parent: &[Hop]) -> bool {
    let (made, own) = outlined(graph, parent);
    if made.is_none() && own.is_none() {
        return true;
    }
    let past = own.is_none()
        && made.is_some_and(|(i, _)| {
            road(graph, parent)[i..]
                .iter()
                .any(|h| graph.beats.get(&h.beat).is_some_and(|b| b.kept_going))
        });
    past || Resolver::new(graph, parent, None)
        .prompts()
        .iter()
        .filter(|p| p.id == STEER_PROMPT || p.id == STORY_PROMPT)
        .filter(|p| made.is_none_or(|(_, b)| !b.used.contains(&p.rev)))
        // (What the author wrote before their own outline, they had in mind.)
        .any(|p| own.is_none_or(|o| p.at > o.at))
}

/// The author's story, direction or outline as it stands at a beat.
fn told<'a>(prompts: &[&'a PromptRev]) -> Vec<&'a str> {
    prompts
        .iter()
        .filter(|p| [STEER_PROMPT, STORY_PROMPT, OUTLINE_PROMPT].contains(&p.id.as_str()))
        .map(|p| p.rev.as_str())
        .collect()
}

/// Has the author said something new since the script was written?
fn redirected(graph: &Graph, parent: &[Hop]) -> bool {
    let Some((b, _)) = script_of(graph, parent) else {
        return false;
    };
    told(&Resolver::new(graph, parent, None).prompts())
        .iter()
        .any(|r| !b.used.iter().any(|u| u == r))
}

/// What follows a beat, by the script.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Outcome {
    /// The choice whose ways meet after it.
    pub back: Option<BeatId>,
    pub ends_scene: bool,
    pub ends_story: bool,
    /// What comes next, as written.
    pub then: Option<String>,
}

/// What follows the beat after `parent`, which is the moment `at` in `script`.
pub fn outcome(graph: &Graph, parent: &[Hop], script: &Script, at: &[usize]) -> Outcome {
    if script.at(at).is_some_and(|m| !m.ways.is_empty()) {
        return Outcome::default();
    }
    let mut open: Vec<Fork> = forks(graph, parent).0;
    let mut script = script;
    let mut at = at.to_vec();
    let mut back = None;
    let mut own_scene = false;
    loop {
        if let Some(m) = script.at(&after(&at)) {
            return Outcome {
                back,
                then: Some(m.happens.clone()),
                ..Outcome::default()
            };
        }
        if let Some(way) = script.way(&at) {
            if way.then == Then::Apart {
                return Outcome {
                    ends_scene: true,
                    ends_story: script.last,
                    ..Outcome::default()
                };
            }
            own_scene |= way.then == Then::OwnScene;
            back = open.pop().map(|f| f.beat).or(back);
            at.truncate(at.len() - 2);
        } else if let Some(f) = &script.way_of {
            open.retain(|o| &o.beat != f);
            back = Some(f.clone());
            // On in the script the choice is from.
            let outer = parent
                .iter()
                .rposition(|h| &h.beat == f)
                .and_then(|i| script_of(graph, &parent[..=i]))
                .zip(graph.beats.get(f))
                .filter(|(_, b)| !b.moment.is_empty());
            let Some(((_, s), b)) = outer else {
                return Outcome {
                    back,
                    ..Outcome::default()
                };
            };
            (script, at) = (s, b.moment.clone());
        } else {
            let ends_story = script.last;
            // On a scene of its own first, its ways stay apart until that one is over.
            let back = (!ends_story && !own_scene)
                .then(|| open.first().map(|f| f.beat.clone()).or(back))
                .flatten();
            return Outcome {
                back,
                ends_scene: true,
                ends_story,
                then: None,
            };
        }
    }
}

/// How the beat that is this moment goes on (`out`: what follows it).
pub fn next_of(m: &Moment, out: &Outcome, meets: Option<String>) -> Next {
    if m.ways.is_empty() {
        return if out.ends_story {
            Next::End
        } else {
            Next::Continue
        };
    }
    let meets = meets.unwrap_or_else(|| "The next scene.".into());
    let told = |w: &Way| {
        let all: Vec<&str> = w.moments.iter().map(|m| m.happens.trim()).collect();
        all.join(" ")
    };
    match &m.on {
        Some(on) => Next::Depends {
            on: on.clone(),
            ways: m.ways.iter().map(|w| w.label.clone()).collect(),
            meets,
            so: m.ways.iter().map(told).collect(),
        },
        None => Next::Choices {
            choices: m
                .ways
                .iter()
                .map(|w| Choice {
                    label: w.label.clone(),
                    likely: w.likely,
                    own: false,
                    lasting: (w.then == Then::Apart).then_some(true),
                    way: Some(told(w)).filter(|t| !t.is_empty()),
                    leaves: Some(w.leaves.clone()).filter(|t| !t.is_empty()),
                })
                .collect(),
            meets: Some(meets),
        },
    }
}

/// What everyone goes on to after the choice at `at` (None: the next scene).
pub fn meets_at(graph: &Graph, parent: &[Hop], script: &Script, at: &[usize]) -> Option<String> {
    if let Some(m) = script.at(&after(at)) {
        return Some(m.happens.clone());
    }
    if let Some(m) = script.at(at).filter(|m| !m.meets.is_empty()) {
        return Some(m.meets.clone());
    }
    // As for a moment there without the choice.
    let mut plain = script.clone();
    let mut list = &mut plain.moments;
    let mut rest = at;
    while let [i, w, more @ ..] = rest {
        list = &mut list.get_mut(*i)?.ways.get_mut(*w)?.moments;
        rest = more;
    }
    let m = list.get_mut(*rest.first()?)?;
    m.ways.clear();
    outcome(graph, parent, &plain, at).then
}

/// The earlier picks everyone who comes this way has made, that something may still come
/// of: as the storyteller last judged each.
pub fn open_picks(graph: &Graph, parent: &[Hop]) -> Vec<Fork> {
    let mut met = forks(graph, parent).1;
    let mut over: Vec<&str> = vec![];
    for h in parent {
        for p in graph
            .beats
            .get(&h.beat)
            .and_then(|b| b.script.as_ref())
            .iter()
            .flat_map(|s| &s.picks)
        {
            over.retain(|o| *o != p.on);
            if p.when == When::Done {
                over.push(&p.on);
            }
        }
    }
    met.retain(|f| !over.contains(&f.beat.as_str()));
    met
}

/// A choice's options: label, what came of it, and what it left.
pub fn options(graph: &Graph, fork: &str) -> Vec<(String, String, String)> {
    let Some(b) = graph.beats.get(fork) else {
        return vec![];
    };
    match &b.next {
        Next::Choices { choices, .. } => choices
            .iter()
            .enumerate()
            .map(|(x, c)| {
                // One of the reader's own: as its way was written since.
                let own = graph
                    .follow(fork, x, None)
                    .and_then(|b| b.script.as_ref())
                    .filter(|s| s.way_of.as_deref() == Some(fork));
                let told = own.map(|s| {
                    let all: Vec<&str> = s.moments.iter().map(|m| m.happens.trim()).collect();
                    all.join(" ")
                });
                (
                    c.label.trim().to_string(),
                    c.way.clone().or(told).unwrap_or_default(),
                    c.leaves
                        .clone()
                        .or(own.map(|s| s.leaves.clone()))
                        .unwrap_or_default(),
                )
            })
            .collect(),
        Next::Depends { ways, so, .. } => ways
            .iter()
            .enumerate()
            .map(|(i, w)| {
                (
                    w.trim().to_string(),
                    so.get(i).cloned().unwrap_or_default(),
                    String::new(),
                )
            })
            .collect(),
        _ => vec![],
    }
}

/// What the storyteller wrote before a beat: its notes, the script, and the scene's plan
/// when one opens.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Written {
    pub notes: Option<String>,
    /// The outline, when it was written again.
    pub outline: Option<String>,
    pub scene: Option<ScenePlan>,
    pub script: Script,
}

/// The whole story as outlined before a scene is written.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Drafted {
    pub notes: Option<String>,
    pub outline: String,
}

/// What a script is held to.
#[derive(Clone, Debug, Default)]
pub struct Bounds {
    /// The story may end with this scene.
    pub may_end: bool,
    /// Beats already gone by without a choice, and the most the author wants (0: no limit).
    /// Beats so far, and the fewest the author wants before the story may end.
    pub so_far: usize,
    pub min_beats: usize,
    pub since_choice: usize,
    pub choice_max: usize,
    /// The author wrote what they want (so there are things asked for).
    pub asks: bool,
    /// Open picks: the choice's beat and its options' labels.
    pub picks: Vec<(BeatId, Vec<String>)>,
}

pub fn bounds(graph: &Graph, parent: &[Hop]) -> Bounds {
    let s = Resolver::new(graph, parent, None).settings().story;
    // Asked to keep going at its end: not over with the very next scene.
    let kept = parent
        .iter()
        .rposition(|h| graph.beats.get(&h.beat).is_some_and(|b| b.kept_going));
    Bounds {
        may_end: kept
            .is_none_or(|k| crate::model::scene_start(graph, parent).is_some_and(|i| i > k)),
        so_far: parent.len(),
        min_beats: s.min_beats as usize,
        since_choice: since_choice(graph, parent),
        choice_max: s.choice_max as usize,
        asks: !Resolver::new(graph, parent, None)
            .prompt(STORY_PROMPT)
            .is_none_or(|p| p.text.trim().is_empty()),
        picks: open_picks(graph, parent)
            .into_iter()
            .map(|f| {
                let labels = options(graph, &f.beat).into_iter().map(|o| o.0).collect();
                (f.beat, labels)
            })
            .collect(),
    }
}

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

/// A script as the storyteller writes it: plain text, laid out like one. (As one JSON
/// object under a schema it was as short as the schema let it be: one moment, nothing
/// asked for, the choices in a note. 2026-12-25, a real run.)
#[derive(Default)]
struct Read {
    notes: String,
    outline: String,
    scene: ScenePlan,
    moments: Vec<Moment>,
    leaves: String,
    asked: Vec<Asked>,
    picks: Vec<(usize, When)>,
    ends: bool,
}

/// The part of the reply a line is in.
#[derive(Clone, Copy, PartialEq)]
enum Part {
    None,
    Notes,
    Outline,
    Asked,
    Scene,
    Script,
    Picks,
}

/// What follows `head` when `line` starts with it (any case; a colon after it is dropped).
fn after_head<'a>(line: &'a str, head: &str) -> Option<&'a str> {
    let start = line.get(..head.len())?;
    let rest = &line[head.len()..];
    (start.eq_ignore_ascii_case(head) && !rest.starts_with(|c: char| c.is_alphanumeric()))
        .then(|| rest.trim_start_matches([':', ' ', '.']).trim())
}

/// A list item's text ("* ", "- ", "3. ").
fn item(line: &str) -> Option<&str> {
    if let Some(r) = line.strip_prefix(['*', '-', '•', '–']) {
        return Some(r.trim());
    }
    let n = line.trim_start_matches(|c: char| c.is_ascii_digit());
    (n.len() < line.len())
        .then(|| n.strip_prefix(['.', ')']))
        .flatten()
        .map(str::trim)
}

/// What stands in a blank of the layout, when it was filled in brackets and all.
fn filled(x: &str) -> &str {
    let x = x.trim();
    x.strip_prefix('[')
        .and_then(|x| x.strip_suffix(']'))
        .map_or(x, str::trim)
}

/// "what it is: later": the last word says when.
fn when_of(text: &str) -> Option<(&str, When)> {
    let read = |w: &str| {
        let w = w.trim_start_matches(|c: char| !c.is_alphanumeric());
        let word = w.split(|c: char| !c.is_alphanumeric()).next()?;
        match word.to_lowercase().as_str() {
            "now" => Some(When::Now),
            "later" => Some(When::Later),
            "done" => Some(When::Done),
            _ => None,
        }
    };
    // "the storm: later (when it breaks)", or "the storm (later)", "the storm - later".
    if let Some((what, w)) = text.rsplit_once(':')
        && let Some(when) = read(w)
    {
        return Some((what.trim(), when));
    }
    let end = text.trim_end_matches(|c: char| !c.is_alphanumeric());
    let at = end.rfind(|c: char| !c.is_alphanumeric())?;
    let what = end[..at].trim_end_matches(|c: char| !c.is_alphanumeric());
    Some((what, read(&end[at..])?))
}

/// A choice being read: how far in it's written, and whether its options are further in.
type Open = (Moment, (usize, bool));

/// Read the layout. A line that is no item, head or option goes on with the one before.
fn read(reply: &str) -> Read {
    let mut out = Read::default();
    let mut part = Part::None;
    // The choices the moments are inside of, the outermost first, each with the
    // indentation it was written at.
    let mut open: Vec<Open> = vec![];
    fn list<'a>(out: &'a mut Read, open: &'a mut [Open]) -> &'a mut Vec<Moment> {
        match open.last_mut() {
            Some((m, _)) if !m.ways.is_empty() => &mut m.ways.last_mut().expect("a way").moments,
            _ => &mut out.moments,
        }
    }
    fn close(out: &mut Read, open: &mut Vec<Open>) {
        if let Some((m, _)) = open.pop() {
            list(out, open).push(m);
        }
    }
    for raw in reply.lines() {
        let indent = raw.len() - raw.trim_start().len();
        let clean = raw.replace("**", "").replace("__", "");
        let line = clean.trim().trim_start_matches('#').trim();
        if line.is_empty() || line.chars().all(|c| "`-=*_".contains(c)) {
            continue;
        }
        let head = |h: &str| after_head(line, h);
        if let Some(x) = head("BIGGER STORY") {
            part = Part::Notes;
            out.notes = x.to_string();
            continue;
        }
        if part != Part::Script && head("OUTLINE").is_some_and(str::is_empty) {
            part = Part::Outline;
            continue;
        }
        // (In an outline only on a line of its own: a scene in it may begin with the word.)
        if part != Part::Script
            && head("ASKED").is_some_and(|x| part != Part::Outline || x.is_empty())
        {
            part = Part::Asked;
            continue;
        }
        if part != Part::Script && head("SCENE").is_some_and(str::is_empty) {
            part = Part::Scene;
            continue;
        }
        if head("SCRIPT").is_some_and(str::is_empty) {
            part = Part::Script;
            continue;
        }
        if head("EARLIER PICKS").is_some() {
            part = Part::Picks;
            continue;
        }
        if let Some(x) = head("STORY ENDS") {
            out.ends = x.to_lowercase().starts_with("yes");
            part = Part::None;
            continue;
        }
        match part {
            Part::None => {}
            Part::Notes => {
                if !out.notes.is_empty() {
                    out.notes.push('\n');
                }
                out.notes.push_str(line);
            }
            Part::Outline => {
                if !out.outline.is_empty() {
                    out.outline.push('\n');
                }
                // (As laid out: a scene's own lines are further in than its number.)
                out.outline.push_str(clean.trim_end());
            }
            Part::Asked => {
                if let Some((what, when)) = when_of(item(line).unwrap_or(line))
                    && !what.is_empty()
                {
                    out.asked.push(Asked {
                        what: what.into(),
                        when,
                    });
                }
            }
            Part::Scene => {
                let line = item(line).unwrap_or(line);
                let p = &mut out.scene;
                if let Some(x) = after_head(line, "Title") {
                    p.title = x.trim_matches('"').into();
                } else if let Some(x) = after_head(line, "Where") {
                    p.place = x.into();
                } else if let Some(x) = after_head(line, "Who") {
                    p.who = x
                        .split([',', ';'])
                        .map(|w| w.trim().trim_end_matches('.').to_string())
                        .filter(|w| !w.is_empty())
                        .collect();
                } else if let Some(x) = after_head(line, "Point") {
                    p.point = x.into();
                } else if let Some(x) = after_head(line, "Ends") {
                    p.ends = x.into();
                }
            }
            Part::Picks => {
                if let Some((what, when)) = when_of(item(line).unwrap_or(line))
                    && let Some(n) = number(what)
                {
                    out.picks.push((n, when));
                }
            }
            Part::Script => {
                let text = item(line).map(filled);
                let bare = text.unwrap_or(line);
                if after_head(bare, "END CHOICE").is_some()
                    || after_head(bare, "END PICK").is_some()
                {
                    close(&mut out, &mut open);
                    continue;
                }
                // A choice left open by the layout: closed by what's written further out.
                let starts = |h| after_head(bare, h);
                if text.is_some() || starts("CHOICE").is_some() || starts("PICK").is_some() {
                    // (Its options further in than itself: then what's as far out as it
                    // comes after it.)
                    while open.last().is_some_and(|(m, at)| {
                        !m.ways.is_empty() && (indent < at.0 || (indent == at.0 && at.1))
                    }) {
                        close(&mut out, &mut open);
                    }
                }
                if let Some(x) = line.strip_prefix('>') {
                    if let Some((m, at)) = open.last_mut() {
                        at.1 |= indent > at.0;
                        let (label, likely) = label(filled(x));
                        m.ways.push(Way {
                            label,
                            likely,
                            ..Way::default()
                        });
                    }
                } else if text.is_none()
                    && let Some((m, _)) = open.last_mut()
                    && let Some((h, x)) = line.split_once(':')
                    && h.trim().eq_ignore_ascii_case("meet")
                {
                    m.meets = filled(x).into();
                } else if let Some(x) = starts("CHOICE") {
                    open.push((
                        Moment {
                            happens: filled(x).into(),
                            ..Moment::default()
                        },
                        (indent, false),
                    ));
                } else if let Some(x) = starts("PICK")
                    && let Some((n, x)) = x.split_once(':')
                    && let Some(n) = number(n)
                {
                    open.push((
                        Moment {
                            happens: filled(x).into(),
                            // (Its number: put right in `parse`.)
                            on: Some(n.to_string()),
                            ..Moment::default()
                        },
                        (indent, false),
                    ));
                } else if let Some(x) = starts("Leaves") {
                    match open.last_mut().and_then(|(m, _)| m.ways.last_mut()) {
                        Some(w) => w.leaves = filled(x).into(),
                        None => out.leaves = filled(x).into(),
                    }
                } else if let Some(x) = starts("Then") {
                    if let Some(w) = open.last_mut().and_then(|(m, _)| m.ways.last_mut()) {
                        let x = x.to_lowercase();
                        w.then = if x.contains("own scene") {
                            Then::OwnScene
                        } else if x.contains("apart") {
                            Then::Apart
                        } else {
                            Then::Together
                        };
                    }
                } else if let Some(x) = text {
                    list(&mut out, &mut open).push(Moment {
                        happens: x.into(),
                        ..Moment::default()
                    });
                } else {
                    // Goes on from the line before.
                    let last = match open.last_mut() {
                        Some((m, _)) if m.ways.is_empty() => Some(&mut m.happens),
                        _ => list(&mut out, &mut open).last_mut().map(|m| &mut m.happens),
                    };
                    if let Some(h) = last {
                        h.push(' ');
                        h.push_str(line);
                    }
                }
            }
        }
    }
    while !open.is_empty() {
        close(&mut out, &mut open);
    }
    out
}

/// The number in "PICK 2".
fn number(s: &str) -> Option<usize> {
    let d: String = s
        .chars()
        .skip_while(|c| !c.is_ascii_digit())
        .take_while(char::is_ascii_digit)
        .collect();
    d.parse().ok()
}

/// An option's label, and how likely it is to be picked when it says ("(60%)").
fn label(x: &str) -> (String, Option<f32>) {
    let mut x = x.trim();
    let mut likely = None;
    if let Some((l, p)) = x.rsplit_once('(')
        && let Some(p) = p.trim_end().strip_suffix("%)")
        && let Ok(p) = p.trim().parse::<f32>()
    {
        (x, likely) = (l.trim(), Some((p / 100.0).clamp(0.0, 1.0)));
    }
    let quotes = ['"', '“', '”', '\''];
    (x.trim_matches(quotes).trim().to_string(), likely)
}

/// The outline in a reply, when there is one ("as it was": the one that stands), without
/// the brackets of the layout.
fn outline_in(text: &str) -> Option<String> {
    let says = text
        .trim_matches(|c: char| !c.is_alphanumeric())
        .to_lowercase();
    let text = text.trim_matches('\n').trim_end();
    (!text.trim().is_empty() && !says.starts_with("as it was"))
        .then(|| text.replace(['[', ']'], ""))
}

/// Read an outline of the whole story (`Err`: said back to the storyteller).
pub fn parse_outline(reply: &str, last_try: bool) -> Result<Drafted, String> {
    let r = read(reply);
    let outline = match outline_in(&r.outline) {
        Some(o) => o,
        // Written without its heading: all of it is the outline.
        None if last_try && !reply.trim().is_empty() => reply.trim().to_string(),
        None => {
            return Err("nothing under OUTLINE: write the story out there, scene by scene".into());
        }
    };
    Ok(Drafted {
        notes: Some(r.notes.trim().to_string()).filter(|n| !n.is_empty()),
        outline,
    })
}

/// Read a script. What it says of itself has to hold (`Err`: said back to the
/// storyteller); with `last_try`, it's taken as far as it does.
pub fn parse(reply: &str, due: &Due, b: &Bounds, last_try: bool) -> Result<Written, String> {
    let mut w = read(reply);
    let id = |n: usize| b.picks.get(n.checked_sub(1)?).map(|p| p.0.clone());
    fn name(list: &mut [Moment], id: &dyn Fn(usize) -> Option<BeatId>) {
        for m in list {
            if let Some(n) = &m.on {
                // (One that isn't there is said back by `check`.)
                m.on = Some(
                    n.parse()
                        .ok()
                        .and_then(id)
                        .unwrap_or_else(|| format!("PICK {n}")),
                );
            }
            for w in &mut m.ways {
                name(&mut w.moments, id);
            }
        }
    }
    name(&mut w.moments, &id);
    let mut script = Script {
        moments: w.moments,
        last: w.ends && b.may_end,
        way_of: match due {
            Due::Way(f) => Some(f.clone()),
            _ => None,
        },
        leaves: w.leaves.trim().to_string(),
        asked: w.asked,
        picks: w
            .picks
            .into_iter()
            .filter_map(|(n, when)| Some(Owed { on: id(n)?, when }))
            .collect(),
    };
    // One the storyteller said nothing of is still open.
    for (on, _) in &b.picks {
        if matches!(due, Due::Way(_)) || script.picks.iter().any(|p| &p.on == on) {
            continue;
        }
        let back = script.moments.iter().any(|m| m.on.as_ref() == Some(on));
        script.picks.push(Owed {
            on: on.clone(),
            when: if back { When::Now } else { When::Later },
        });
    }
    let nth = |on: &str| {
        let n = b.picks.iter().position(|p| p.0 == on).map_or(0, |n| n + 1);
        format!("PICK {n}")
    };
    check(&mut script.moments, b, last_try)?;
    if script.moments.is_empty() {
        return Err(
            "no moments under SCRIPT (each on a line of its own that starts with \"* \")".into(),
        );
    }
    if matches!(due, Due::Way(_)) {
        return Ok(Written {
            script,
            ..Written::default()
        });
    }
    let returns: Vec<&BeatId> = script
        .moments
        .iter()
        .filter_map(|m| m.on.as_ref())
        .collect();
    // Said to come back, but nowhere in the scene: it's still owed.
    let back: Vec<BeatId> = returns.into_iter().cloned().collect();
    for p in &mut script.picks {
        if p.when == When::Now && !back.contains(&p.on) {
            p.when = When::Later;
        }
    }
    let owed: Vec<String> = script
        .asked
        .iter()
        .filter(|a| a.when == When::Later)
        .map(|a| a.what.trim().to_string())
        .chain(
            script
                .picks
                .iter()
                .filter(|p| p.when == When::Later)
                .map(|p| format!("what {} left", nth(&p.on))),
        )
        .collect();
    if script.last && !owed.is_empty() {
        if !last_try {
            return Err(format!(
                "the story can't end with this scene while something is still to come \"later\" ({}): put it in this scene, or let the story go on",
                owed.join("; ")
            ));
        }
        script.last = false;
    }
    if !last_try && b.asks && script.asked.is_empty() {
        return Err("nothing listed under ASKED: go through the author's Story and list each thing it asks for, with \"now\", \"later\" or \"done\"".into());
    }
    // Over before the author wants it to be, for whoever takes the shortest way.
    let beats = b.so_far + shortest(&script.moments);
    if script.last && beats < b.min_beats {
        if !last_try {
            return Err(format!(
                "the story can't end with this scene: that's {beats} beats in all, and the author wants at least {}. Give what is left of the OUTLINE more story before its end, and let this scene lead on to it",
                b.min_beats
            ));
        }
        script.last = false;
    }
    // Past what the author set without a single decision. (Just when it comes in the scene
    // is the storyteller's, who knows what the author set.)
    let decides = |m: &Moment| m.on.is_none() && !m.ways.is_empty();
    let quiet = b.since_choice + script.moments.len();
    if !last_try
        && b.choice_max > 0
        && !script.last
        && quiet > b.choice_max
        && !script.moments.iter().any(decides)
    {
        return Err(format!(
            "nothing for the player to decide: by the end of it they'd have gone {quiet} beats without a choice, and the author wants one at least every {}",
            b.choice_max
        ));
    }
    let scene = (*due == Due::Scene).then(|| {
        let mut p = w.scene;
        if p.title.trim().is_empty() {
            p.title = "Scene".into();
        }
        p
    });
    Ok(Written {
        notes: Some(w.notes.trim().to_string()).filter(|n| !n.is_empty()),
        outline: outline_in(&w.outline),
        scene,
        script,
    })
}

/// Which rule a refusal is about, for the content-free log.
pub fn refusal(err: &str) -> &'static str {
    [
        ("no moments", "empty"),
        ("still to come", "owed"),
        ("beats in all", "early"),
        ("ASKED", "asked"),
        ("nothing for the player to decide", "choice"),
        ("after its colon", "blank"),
        ("decided this already", "again"),
        ("isn't one of those listed", "pick"),
        ("two options or more", "options"),
        ("nothing happens on the way", "way"),
    ]
    .iter()
    .find(|(x, _)| err.contains(x))
    .map_or("other", |(_, k)| k)
}

/// How many moments the shortest way through has.
fn shortest(list: &[Moment]) -> usize {
    list.iter()
        .map(|m| {
            1 + m
                .ways
                .iter()
                .map(|w| shortest(&w.moments))
                .min()
                .unwrap_or(0)
        })
        .sum()
}

/// Are these the options of that choice?
fn same(labels: &[String], ways: &[Way]) -> bool {
    let plain = |s: &str| s.to_lowercase().replace(|c: char| !c.is_alphanumeric(), "");
    labels.len() == ways.len()
        && labels
            .iter()
            .zip(ways)
            .all(|(l, w)| plain(l) == plain(&w.label))
}

/// The moments themselves: choices that are choices, picks that exist.
fn check(list: &mut Vec<Moment>, b: &Bounds, last_try: bool) -> Result<(), String> {
    list.retain(|m| !m.happens.trim().is_empty() || !m.ways.is_empty());
    // Nothing said of what happens where the ways part: they part at the moment before (it
    // would be a screen with nothing on it).
    let mut i = 0;
    while i < list.len() {
        if !list[i].happens.trim().is_empty() {
            i += 1;
        } else if i > 0 && list[i - 1].ways.is_empty() {
            let m = list.remove(i);
            list[i - 1].ways = m.ways;
            list[i - 1].on = m.on;
            list[i - 1].meets = m.meets;
        } else if last_try {
            list.remove(i);
        } else {
            return Err(
                "a CHOICE or PICK with nothing after its colon: say what happens there".into(),
            );
        }
    }
    for m in list {
        // The same options as an earlier choice: it's been decided (2026-12-25, a real run:
        // asked again in the next scene, word for word).
        if m.on.is_none()
            && let Some(n) = b.picks.iter().position(|(_, l)| same(l, &m.ways))
        {
            if !last_try {
                return Err(format!(
                    "the player has decided this already (PICK {}), and what came of it has been played: go on from after it, with new events, and a CHOICE about something else",
                    n + 1
                ));
            }
            m.on = Some(b.picks[n].0.clone());
        }
        if let Some(on) = &m.on {
            let labels = b.picks.iter().find(|(id, _)| id == on).map(|(_, l)| l);
            match labels {
                // Under the choice's own labels, one for each.
                Some(l) if l.len() == m.ways.len() => {
                    for (w, l) in m.ways.iter_mut().zip(l) {
                        w.label = l.clone();
                    }
                }
                _ if last_try => {
                    m.on = None;
                    m.ways.clear();
                }
                _ => {
                    return Err(format!(
                        "an earlier PICK in the SCRIPT ({on}) isn't one of those listed, or doesn't have each of its options"
                    ));
                }
            }
        } else if !m.ways.is_empty() {
            let mut seen: Vec<String> = vec![];
            let clear = m.ways.iter().all(|w| {
                let l = w.label.to_lowercase();
                let new = !l.is_empty() && !seen.contains(&l);
                seen.push(l);
                new
            });
            if m.ways.len() < 2 || !clear {
                if !last_try {
                    return Err(
                        "a choice needs two options or more, each with a label of its own".into(),
                    );
                }
                m.ways.clear();
            }
        }
        for w in &mut m.ways {
            check(&mut w.moments, b, last_try)?;
            if w.moments.is_empty() {
                if !last_try {
                    return Err(format!("nothing happens on the way of \"{}\"", w.label));
                }
                w.moments.push(Moment {
                    happens: format!("What comes of it: {}", w.label),
                    ..Moment::default()
                });
            }
        }
    }
    Ok(())
}

/// The moments from `at` to the end of the way (or scene) it's on, as lines.
pub fn left(script: &Script, at: &[usize]) -> String {
    script
        .list(at)
        .zip(at.last())
        .and_then(|(list, i)| list.get(*i..))
        .map(outline)
        .unwrap_or_default()
}

/// A script as lines, for the storyteller to go on from.
pub fn outline(moments: &[Moment]) -> String {
    fn put(out: &mut String, list: &[Moment], pad: usize) {
        for m in list {
            let sp = "  ".repeat(pad);
            let _ = writeln!(out, "{sp}- {}", m.happens.trim());
            for w in &m.ways {
                let _ = writeln!(out, "{sp}  \"{}\":", w.label.trim());
                put(out, &w.moments, pad + 2);
            }
        }
    }
    let mut out = String::new();
    put(&mut out, moments, 0);
    out
}

/// A script's shape without its words, for the content-free log: a dot for each moment,
/// each choice's ways in brackets ("..(....|...).").
pub fn shape(moments: &[Moment]) -> String {
    moments
        .iter()
        .map(|m| {
            if m.ways.is_empty() {
                return ".".to_string();
            }
            let ways: Vec<String> = m
                .ways
                .iter()
                .map(|w| {
                    let mark = match w.then {
                        Then::Together => "",
                        Then::OwnScene => ">",
                        Then::Apart => "!",
                    };
                    shape(&w.moments) + mark
                })
                .collect();
            let sign = if m.on.is_some() { "*" } else { "" };
            format!(".{sign}({})", ways.join("|"))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Path, Record, Show};
    use serde_json::json;

    fn m(happens: &str) -> Moment {
        Moment {
            happens: happens.into(),
            ..Moment::default()
        }
    }

    fn way(label: &str, moments: Vec<Moment>, then: Then) -> Way {
        Way {
            label: label.into(),
            moments,
            leaves: format!("{label} left this"),
            then,
            ..Way::default()
        }
    }

    fn ask(happens: &str, ways: Vec<Way>) -> Moment {
        Moment { ways, ..m(happens) }
    }

    /// Plays a story the way the engine does: each beat at its spot, going on as the
    /// script says.
    struct Play {
        g: Graph,
        n: usize,
    }

    impl Play {
        fn new() -> Self {
            Self {
                g: Graph::default(),
                n: 0,
            }
        }

        /// The next beat on `path` (`new`: the script written before it); its outcome.
        fn beat(&mut self, path: &mut Path, new: Option<Script>) -> Outcome {
            let s = match &new {
                Some(s) => Spot {
                    script: s.clone(),
                    at: vec![0],
                },
                None => spot(&self.g, path).expect("a spot"),
            };
            let o = outcome(&self.g, path, &s.script, &s.at);
            let meets = meets_at(&self.g, path, &s.script, &s.at);
            self.n += 1;
            let id = format!("b{}", self.n);
            let b: Beat = serde_json::from_value(json!({
                "id": id, "origin": null, "epoch": 0, "lines": [], "show": Show::Keep,
                "next": next_of(&s.moment(), &o, meets), "pending": false, "at": self.n,
                "moment": s.at, "script": new, "back": o.back, "ends_scene": o.ends_scene,
            }))
            .unwrap();
            self.g.apply(Record::Beat(b));
            path.push(Hop {
                beat: id,
                exit: Some(0),
            });
            o
        }

        fn pick(&self, path: &mut Path, exit: usize) {
            path.last_mut().unwrap().exit = Some(exit);
        }

        fn happens(&self, path: &Path) -> String {
            spot(&self.g, path).map_or("-".into(), |s| s.moment().happens)
        }
    }

    #[test]
    fn a_pick_plays_out_its_own_moments_then_all_meet() {
        let mut p = Play::new();
        let small = ask(
            "a smaller thing",
            vec![
                way("Yes", vec![m("yes 1")], Then::Together),
                way("No", vec![m("no 1"), m("no 2")], Then::Together),
            ],
        );
        let script = Script {
            moments: vec![
                m("one"),
                ask(
                    "decide",
                    vec![
                        way(
                            "Stay",
                            vec![m("stay 1"), m("stay 2"), m("stay 3")],
                            Then::Together,
                        ),
                        way("Go", vec![m("go 1"), small], Then::Together),
                    ],
                ),
                m("after"),
            ],
            ..Script::default()
        };
        let mut a: Path = vec![];
        assert_eq!(due(&p.g, &a), Some(Due::Scene));
        p.beat(&mut a, Some(script));
        assert_eq!(p.happens(&a), "decide");
        p.beat(&mut a, None);
        let Next::Choices { choices, meets } = &p.g.beats["b2"].next else {
            panic!("no choice")
        };
        assert_eq!(meets.as_deref(), Some("after"));
        assert_eq!(choices[0].way.as_deref(), Some("stay 1 stay 2 stay 3"));
        assert_eq!(choices[1].leaves.as_deref(), Some("Go left this"));
        let mut b = a.clone();
        // Three moments of its own, then back.
        for i in 1..=3 {
            assert_eq!(p.happens(&a), format!("stay {i}"));
            let o = p.beat(&mut a, None);
            assert_eq!(o.back.is_some(), i == 3);
        }
        assert_eq!(p.happens(&a), "after");
        assert!(due(&p.g, &a).is_none());
        // The other way, with a choice of its own at its end: both meet in the same place.
        p.pick(&mut b, 1);
        p.beat(&mut b, None);
        p.beat(&mut b, None);
        p.pick(&mut b, 1);
        assert!(p.beat(&mut b, None).back.is_none());
        let o = p.beat(&mut b, None);
        assert_eq!(
            o.back.as_deref(),
            Some("b2"),
            "past the smaller one, to where all meet"
        );
        assert_eq!(p.happens(&b), "after");
        let o = p.beat(&mut b, None);
        assert!(o.ends_scene && o.back.is_none() && !o.ends_story);
        assert_eq!(due(&p.g, &b), Some(Due::Scene));
        // The pick is behind everyone who comes this way; the smaller one only some.
        let met = open_picks(&p.g, &b);
        assert_eq!(
            met.iter().map(|f| f.beat.as_str()).collect::<Vec<_>>(),
            ["b2"]
        );
    }

    #[test]
    fn a_scene_ending_on_a_choice_meets_in_the_next() {
        let mut p = Play::new();
        let script = Script {
            moments: vec![ask(
                "decide",
                vec![
                    way("Stay", vec![m("stay 1"), m("stay 2")], Then::Together),
                    way("Go", vec![m("go 1")], Then::OwnScene),
                    way("Betray them", vec![m("betray 1")], Then::Apart),
                ],
            )],
            ..Script::default()
        };
        let mut root: Path = vec![];
        p.beat(&mut root, Some(script));
        // Its own rest of the scene, and the next is everyone's.
        let mut a = root.clone();
        p.beat(&mut a, None);
        let o = p.beat(&mut a, None);
        assert_eq!((o.back.as_deref(), o.ends_scene), (Some("b1"), true));
        assert_eq!(due(&p.g, &a), Some(Due::Scene));
        // A scene of its own first: still apart, until that one is over.
        let mut b = root.clone();
        p.pick(&mut b, 1);
        let o = p.beat(&mut b, None);
        assert_eq!((o.back, o.ends_scene), (None, true));
        assert_eq!(due(&p.g, &b), Some(Due::Scene));
        assert_eq!(forks(&p.g, &b).0.len(), 1);
        let own = Script {
            moments: vec![m("own 1"), m("own 2")],
            ..Script::default()
        };
        p.beat(&mut b, Some(own));
        let o = p.beat(&mut b, None);
        assert_eq!((o.back.as_deref(), o.ends_scene), (Some("b1"), true));
        // For good: nothing to come back to.
        let mut c = root;
        p.pick(&mut c, 2);
        let o = p.beat(&mut c, None);
        assert_eq!((o.back, o.ends_scene), (None, true));
        assert!(forks(&p.g, &c).0.is_empty());
    }

    #[test]
    fn a_choice_of_the_readers_own_gets_a_way_and_joins_the_rest() {
        let mut p = Play::new();
        let script = Script {
            moments: vec![
                ask(
                    "decide",
                    vec![
                        way("Stay", vec![m("stay 1")], Then::Together),
                        way("Go", vec![m("go 1")], Then::Together),
                    ],
                ),
                m("after"),
            ],
            ..Script::default()
        };
        let mut a: Path = vec![];
        p.beat(&mut a, Some(script));
        if let Next::Choices { choices, .. } = &mut p.g.beats.get_mut("b1").unwrap().next {
            choices.push(Choice {
                label: "Sing".into(),
                likely: None,
                own: true,
                lasting: None,
                way: None,
                leaves: None,
            });
        }
        p.pick(&mut a, 2);
        assert_eq!(due(&p.g, &a), Some(Due::Way("b1".into())));
        let own = Script {
            moments: vec![m("sing 1"), m("sing 2")],
            way_of: Some("b1".into()),
            ..Script::default()
        };
        assert!(p.beat(&mut a, Some(own)).back.is_none());
        assert_eq!(p.happens(&a), "sing 2");
        let o = p.beat(&mut a, None);
        assert_eq!(
            (o.back.as_deref(), o.then.as_deref()),
            (Some("b1"), Some("after"))
        );
        assert_eq!(p.happens(&a), "after");
    }

    #[test]
    fn a_direction_on_a_way_writes_the_rest_of_it() {
        let mut p = Play::new();
        let script = Script {
            moments: vec![
                ask(
                    "decide",
                    vec![
                        way("Stay", vec![m("stay 1"), m("stay 2")], Then::Together),
                        way("Go", vec![m("go 1"), m("go 2")], Then::Apart),
                    ],
                ),
                m("after"),
            ],
            ..Script::default()
        };
        let mut a: Path = vec![];
        p.beat(&mut a, Some(script));
        let mut b = a.clone();
        p.beat(&mut a, None);
        p.pick(&mut b, 1);
        p.beat(&mut b, None);
        assert_eq!(due(&p.g, &a), None);
        p.g.apply(Record::Prompt(PromptRev {
            id: STEER_PROMPT.into(),
            rev: "r1".into(),
            anchor: Some("b1".into()),
            scope: crate::model::Scope::FromHere,
            text: "move along".into(),
            at: 9,
        }));
        assert_eq!(due(&p.g, &a), Some(Due::Way("b1".into())));
        // One that never meets the others keeps to its own.
        assert_eq!(due(&p.g, &b), None);
        let rest = Script {
            moments: vec![m("quick")],
            way_of: Some("b1".into()),
            ..Script::default()
        };
        let o = p.beat(&mut a, Some(rest));
        assert_eq!(
            (o.back.as_deref(), o.then.as_deref()),
            (Some("b1"), Some("after"))
        );
    }

    #[test]
    fn the_last_scene_ends_the_story_each_way() {
        let mut p = Play::new();
        let script = Script {
            moments: vec![ask(
                "decide",
                vec![
                    way("Stay", vec![m("stay 1")], Then::Together),
                    way("Go", vec![m("go 1")], Then::Together),
                ],
            )],
            last: true,
            ..Script::default()
        };
        let mut a: Path = vec![];
        p.beat(&mut a, Some(script));
        let o = p.beat(&mut a, None);
        assert!(o.ends_story && o.ends_scene && o.back.is_none());
        assert_eq!(p.g.beats["b2"].next, Next::End);
    }

    #[test]
    fn a_script_is_held_to_what_it_says() {
        let b = Bounds {
            may_end: true,
            so_far: 10,
            min_beats: 0,
            since_choice: 8,
            choice_max: 10,
            asks: true,
            picks: vec![("b1".into(), vec!["Stay".into(), "Go".into()])],
        };
        let say = |script: &str, asked: &str, pick: &str, ends: &str| {
            format!(
                "**BIGGER STORY**\nNot this: ghosts.\nThe oil was sold.\n\nASKED\n- a storm, at night: {asked}\n\nSCENE\nTitle: The Dock\nWhere: the pier, dusk\nWho: Mira, Tom\nPoint: Tom lies\n\nSCRIPT\n{script}\nEARLIER PICKS\n- PICK 1: {pick}\n\nSTORY ENDS: {ends}\n"
            )
        };
        let back = "* one\n* two\n* three\nPICK 1: a knock\n> Stay\n* a friend\n> Go\n* a stranger\nEND PICK\n";
        let plain = "* one\n* two\n* three\n* four\n";
        let read = |s: &str, last| parse(s, &Due::Scene, &b, last);
        // It can't end with something asked for still to come.
        let early = say(back, "later", "now", "yes");
        assert!(
            read(&early, false)
                .unwrap_err()
                .contains("a storm, at night")
        );
        assert!(!read(&early, true).unwrap().script.last);
        assert!(
            read(&say(back, "now", "now", "yes"), false)
                .unwrap()
                .script
                .last
        );
        // A pick said to come back that isn't in it is still owed (so it can't end there).
        let lost = say(plain, "done", "now", "yes");
        assert!(read(&lost, false).unwrap_err().contains("PICK 1"));
        // Nothing said of what happens where it comes back: it's at the moment before.
        let bare = back.replace("a knock", "");
        let m = read(&say(&bare, "now", "now", "yes"), false)
            .unwrap()
            .script
            .moments;
        assert_eq!((m.len(), m[2].happens.as_str()), (3, "three"));
        assert_eq!((m[2].on.as_deref(), m[2].ways.len()), (Some("b1"), 2));
        let bare = bare.replace("* one\n* two\n* three\n", "");
        assert!(read(&say(&bare, "now", "now", "no"), false).is_err());
        // The layout's brackets left on.
        let m = read(
            &say(
                &back.replace("* two", "* [two]").replace("> Go", "> [Go]"),
                "now",
                "now",
                "yes",
            ),
            false,
        )
        .unwrap()
        .script
        .moments;
        assert_eq!(
            (m[1].happens.as_str(), m[3].ways[1].label.as_str()),
            ("two", "Go")
        );
        // Where the ways of a choice meet is said before them.
        let met = say(
            "* one\nCHOICE: well?\nMeet: [the inn, at dawn]\n> Run\n* a\n> Hide\n* b\nEND CHOICE\n",
            "later",
            "later",
            "no",
        );
        let s = read(&met, false).unwrap().script;
        assert_eq!(
            (s.moments[1].happens.as_str(), s.moments[1].ways.len()),
            ("well?", 2)
        );
        assert_eq!(
            meets_at(&Graph::default(), &[], &s, &[1]).as_deref(),
            Some("the inn, at dawn")
        );
        // What stays of a way, written like one of its moments.
        let stays = say(
            "* one\nCHOICE: well?\n> [Run]\n* [a]\n* [Leaves: tired]\n> [Hide]\n* [b]\nEND CHOICE\n",
            "later",
            "later",
            "no",
        );
        let w = read(&stays, false).unwrap().script.moments[1].ways[0].clone();
        assert_eq!((w.moments.len(), w.leaves.as_str()), (1, "tired"));
        // Asked again what was decided before.
        let again = say(
            "* one\nCHOICE: well?\n> \"Stay.\"\n* a\n> go\n* b\nEND CHOICE\n",
            "later",
            "later",
            "no",
        );
        assert!(read(&again, false).unwrap_err().contains("PICK 1"));
        let m = read(&again, true).unwrap().script.moments;
        assert_eq!(m[1].on.as_deref(), Some("b1"));
        // Too long without a decision.
        let long = say(plain, "later", "later", "no");
        assert!(read(&long, false).unwrap_err().contains("decide"));
        assert!(read(&long, true).is_ok());
        // How long a scene is, is the storyteller's; how long the story is at least, the
        // author's.
        assert!(read(&say("* all of it", "later", "later", "no"), false).is_ok());
        let early = Bounds {
            min_beats: 40,
            ..b.clone()
        };
        let end = say(back, "done", "now", "yes");
        let e = parse(&end, &Due::Scene, &early, false).unwrap_err();
        assert!(e.contains("at least 40"), "{e}");
        assert!(!parse(&end, &Due::Scene, &early, true).unwrap().script.last);
        let w = read(&say(back, "done", "now", "no"), true).unwrap();
        assert_eq!(w.script.moments[3].on.as_deref(), Some("b1"));
        assert_eq!(shape(&w.script.moments), "....*(.|.)");
        assert_eq!(w.notes.unwrap(), "Not this: ghosts.\nThe oil was sold.");
        let p = w.scene.unwrap();
        assert_eq!((p.title.as_str(), p.who.len()), ("The Dock", 2));
    }

    #[test]
    fn an_outline_stands_until_its_written_again() {
        let layout = "BIGGER STORY\nThe oil was sold.\n\nOUTLINE\n1. The Dock: Tom lies.\n   Ends: the lamp is out.\n   Choice: follow him or not\n2. Asked again: he runs.\n";
        let d = parse_outline(layout, false).unwrap();
        assert_eq!(d.notes.as_deref(), Some("The oil was sold."));
        assert!(d.outline.starts_with("1. The Dock") && d.outline.ends_with("he runs."));
        assert!(d.outline.contains("\n   Ends: the lamp is out.\n"));
        assert!(parse_outline("1. The Dock", false).is_err());
        assert_eq!(
            parse_outline("1. The Dock", true).unwrap().outline,
            "1. The Dock"
        );
        let scene = |o: &str| {
            let s = format!(
                "OUTLINE\n{o}\n\nASKED\n- a storm: later\n\nSCENE\nTitle: The Dock\nEnds: the lamp is out\n\nSCRIPT\n* one\n"
            );
            parse(&s, &Due::Scene, &Bounds::default(), false).unwrap()
        };
        assert_eq!(scene("As it was.").outline, None);
        let w = scene("1. The Inn: a fire.");
        // (What comes after it isn't part of it.)
        assert_eq!(w.outline.as_deref(), Some("1. The Inn: a fire."));
        assert_eq!(w.script.asked.len(), 1);
        assert_eq!(w.scene.unwrap().ends, "the lamp is out");

        // Written once, then again only for something new from the author.
        let mut g = Graph::default();
        assert!(outline_due(&g, &[]));
        let b: Beat = serde_json::from_value(json!({
            "id": "b1", "origin": null, "epoch": 0, "lines": [], "show": Show::Keep,
            "next": Next::Continue, "pending": false, "at": 1, "outline": "1. The Dock",
        }))
        .unwrap();
        g.apply(Record::Beat(b));
        let path = vec![Hop {
            beat: "b1".into(),
            exit: Some(0),
        }];
        assert!(!outline_due(&g, &path));
        let told = |id: &str, at: u64, text: &str| {
            Record::Prompt(PromptRev {
                id: id.into(),
                rev: format!("r{at}"),
                anchor: Some("b1".into()),
                scope: crate::model::Scope::FromHere,
                text: text.into(),
                at,
            })
        };
        g.apply(told(STEER_PROMPT, 2, "move along"));
        assert!(outline_due(&g, &path));
        // The author's own outline stands, with what they had said before it.
        g.apply(told(OUTLINE_PROMPT, 3, "1. The Fire"));
        assert_eq!(outline_at(&g, &path), Some("1. The Fire"));
        assert!(!outline_due(&g, &path));
        g.apply(told(STEER_PROMPT, 4, "faster"));
        assert!(outline_due(&g, &path));
    }

    #[test]
    fn an_ask_says_when_in_any_of_the_usual_ways() {
        for t in [
            "The storm: later",
            "The storm: later (in the night)",
            "The storm (later)",
            "The storm - Later.",
        ] {
            assert_eq!(when_of(t), Some(("The storm", When::Later)), "{t}");
        }
        assert_eq!(when_of("The storm"), None);
    }

    #[test]
    fn a_script_reads_however_its_laid_out() {
        let b = Bounds::default();
        let shape_of = |s: &str| {
            let w = parse(s, &Due::Scene, &b, true).unwrap();
            (shape(&w.script.moments), w.script)
        };
        // Choices in choices, closed by END CHOICE.
        let (s, x) = shape_of(
            "SCRIPT\n* a\nCHOICE: which way\n> Stay (60%)\n* b\n  and on\n* c\nCHOICE: smaller\n> Yes\n* d\nLeaves: yes\n> No\n* e\nLeaves: no\nEND CHOICE\nLeaves: stayed\nThen: together\n> \"Go\"\n* f\nLeaves: gone\nThen: own scene\nEND CHOICE\n* g",
        );
        assert_eq!(s, "..(...(.|.)|.>).");
        let w = &x.moments[1].ways;
        assert_eq!(w[0].likely, Some(0.6));
        assert_eq!(w[0].moments[0].happens, "b and on");
        assert_eq!(
            (w[0].leaves.as_str(), w[1].label.as_str()),
            ("stayed", "Go")
        );
        // Indented, numbered, and never closed.
        let (s, _) = shape_of(
            "SCRIPT\n1. a\n2. CHOICE: which\n   > Stay\n     1. b\n     2. c\n   > Go\n     1. d\n3. e\n4. f",
        );
        assert_eq!(s, "..(..|.)..");
    }
}
