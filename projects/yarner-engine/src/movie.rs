//! Movie mode: a film made one video clip at a time, no choices.
//!
//! First the LLM plans the whole film in one turn: its story, its look, its cast (how each
//! one looks and sounds), its scenes (the place, who is where) and every clip in order
//! (its length, cut or continue, who's in it, what happens, every line). Then each clip is
//! a turn of its own that writes that clip out in full from its place in the plan: its
//! shots, what happens moment to moment, its sound, and how it ends. Looks, places and
//! voices go to the video model from the plan word for word, so they hold clip to clip.
//!
//! The video prompt is put together from those fields in the video model's own format
//! (MiniMax-H3's prompt guide: subject definitions, summary, retention analysis, detailed
//! description, soundscape, music). Formatting only: every word in it is the LLM's.

use std::fmt::Write;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::context::{Chat, hash_text, here_direction, next_direction};
use crate::contract::{close_objects, compact};
use crate::model::{
    Graph, Hop, Join, MEDIA_PROMPT, MediaKind, PICTURE_PROMPT, Resolver, STEER_PROMPT,
    STORY_PROMPT, STYLE_PROMPT, Scope, Show, same_name,
};

/// A clip's shortest length (seconds).
pub const CLIP_MIN: f32 = 2.0;
/// The least a clip is written out in, in words per second of film (the video model's
/// guide asks 350 to 500 words for a clip).
const DETAIL_PER_SEC: f32 = 18.0;
/// What a clip is asked to be written out in, in words per second of film.
const AIM_PER_SEC: f32 = 30.0;
/// Speech: the most words a second of film holds.
const WORDS_PER_SEC: f32 = 3.0;
/// A moment's longest (seconds): one beat, so a clip is laid out in several.
const MOMENT_MAX: f32 = 5.0;
/// A plan's length may miss the film's range by this much (seconds), or by this share of
/// its longest if more (moments' lengths are estimates: a short film's 3 s was too tight).
const LENGTH_SLACK: f32 = 3.0;
const LENGTH_SLACK_SHARE: f32 = 0.15;

const MODEL_NOTES: &str = r#"# How the video model works
- It makes one clip at a time, with all of its sound (voices, effects, ambience, music), and remembers nothing of the clip before. What holds the film together is the plan: each one's look, each place, each voice, and where everyone is, written once and given to every clip word for word.
- It is given the reference picture (and voice) of each one in view. Never describe what a reference picture shows, not even a color (your words would override the picture): only what it doesn't show.
- "cut": the clip starts afresh (another angle, another place or time). "continue": the clip starts from the exact last frame of the clip before and carries that moment straight on as one unbroken take (someone keeps walking, a talk goes on, the camera keeps moving).
- Inside one clip the camera can move, and it can cut between a few shots of the same moment (a reaction, the other speaker), each a shot of its own.
- It shows only what a camera and a microphone catch: never thoughts, backstory or meaning, and no titles, captions, credits or text on screen, no blank or black clips."#;

/// The script's turn: the story itself, in prose, before anything is laid out in clips (one
/// turn that had to invent the story and fill in the plan's fields wrote stock scenes).
pub const SCRIPT_PROMPT: &str = r#"You are the screenwriter of a short film, watched straight through: there are no choices. Write its whole script, from the first moment to the last. A video model makes the film from it later, a few seconds at a time.

# What makes it worth watching
- One clear story that fits the length: someone wants something definite, now; something real is in the way; what they try makes it worse or different; they have to choose or act, at a cost; and the end follows from that, while still being a surprise. No scene is there only to set the mood.
- Specific, not stock. Before you write, think of the first version that comes to mind, the one everyone would write, and find what is truer, stranger or funnier in this story, with these people. The author's idea is where it starts, not all of it: bring in what they left open (what each one is hiding, what has just happened, the one odd object or habit that turns out to matter), and never go against what they wrote.
- Each one talks like themselves and nobody else, and wants something from whoever they talk to. People rarely say what they feel or explain what both already know: they dodge, bargain, joke, change the subject, answer a different question. Cut any line that only tells the audience what they can see.
- Talk goes back and forth: a line, an answer, a turn in it. Mix quick exchanges, silences and stretches with no talk at all, so no two scenes move at the same pace.
- Something set up early pays off late. The last image is one we remember, and it means more for what came before.
- Everything is something a camera sees or a microphone hears: no thoughts, no backstory told by a narrator, no text to read on screen. Few people and few places, each used fully.

# How to write it
Plain text, no JSON. First, in a few lines: what each one wants and hides, and how it ends. Then the script, scene by scene: where and when, then what happens in order, moment by moment, in short present-tense sentences, each spoken line on a line of its own as NAME: "the exact words". Write every line that is said. Keep to the length: what you write is all there is time for."#;

pub const PLAN_PROMPT: &str = r#"You are the writer and director of a film made by a video model one clip at a time and watched straight through as one film: there are no choices. Plan the whole film now, from its first clip to its last. Each clip is written out in full later, one at a time, from this plan: it is all you will have to go on, so it settles everything that must stay the same from clip to clip.

{MODEL_NOTES}

# The plan
- "story": the whole story first, beginning to end, in a few sentences: who wants what, what stands in the way, how it turns, how it ends. Know the ending before you lay out a single clip.
- "style": the film's look in one or two sentences (live-action or animated and how, palette, light, lens, grain), the same in every clip.
- "cast": every one who appears, people and creatures and also the places and things that matter, by name (the setup's names exactly as given). "look": exactly how they look at the start, in enough detail to paint them the same every time (build, age, face, hair, clothes, marks; for a place: its layout, materials and light), leaving out all that their reference picture gives (the cast list says what each one's picture gives). "voice": for each one who speaks, how they sound (age, pitch, timbre, accent, pace), the same in every clip; "" for one who never speaks.
- "scenes", in order. "place": where it is, its layout and look, the time of day, the light, the weather. "blocking": where each one is at the scene's start, facing whom or what, to whose left or right. "music": the score under it (instruments, tempo, how it builds) or "none". "changes": each look that changes from this scene on (torn, wet, other clothes): what is different from then on, said so it reads after their look. "clips": the scene's clips in order.
- Each clip: {SECONDS}"join" (when the reply has it: otherwise the film's settings decide); "in_view": everyone seen or heard in it, by cast name; "moments": what happens in it, beat by beat, in order: one moment per beat (one action, one look or reaction, one line), mostly 1 to 4 seconds each, so a clip holds several. Each moment: "do", what is seen (a movement, an expression, a look between them, where someone goes, what the camera does; "" when the moment is only its line){PACE}, and, its "line": {LINE}. This is the film's script and its pacing: a pause, a reaction, someone taking in what was said are moments too. A clip that continues opens on the moment the clip before ended on: its first moment carries that on (a cut may come after it, never first).
- The lines across all the clips are one conversation, written here once: each answers what came before and moves it on, and no one says the same thing twice. Speech takes real time, about two to three words a second.
- Lay the clips out so the story fills the film's length and ends with its last clip: the last clip is the ending (no credits, outtakes, epilogue or repeat after it). Each clip moves the story on and none repeats another. Most clips run near the longest a clip may be."#;

pub const CLIP_PROMPT: &str = r#"You are the writer and director of a film made by a video model one clip at a time and watched straight through as one film. You planned the whole film (your plan is below). Now write one clip out in full, from its place in the plan.

{MODEL_NOTES}

# Writing a clip
- The video model gets only this clip's prompt: what you write here, with the looks, places and voices from your plan word for word. Write everything that is seen and heard, as if it had never seen the film.
- A clip is one or more shots ("shots"), in order: the first "at" 0, each next one a cut at its "at" second, all inside the clip's seconds. Each shot: "in_view": each of the cast seen in it at all, even small or far off, by cast name (only those get their reference picture: anyone else is made up afresh); "opens": the shot's framing and camera (shot size, angle, lens feel) and the picture at its first moment: where each one is in the frame, facing where, doing what, the place around them and the light; "steps": what happens, in order, moment by moment: each one's movements, gestures, expressions and gaze, the camera's moves (push in, pull out, pan, tilt, track, arc, at what speed), the sounds things make. A step where someone speaks has a "line": "who", "how" (emotion, volume, pace: "quietly, close to tears"), and the exact "words"; a step where no one speaks has no "line" at all.
- Keep to the plan's blocking and to where the clip before left everyone: who is on whose left stays so unless someone moves on screen.
- A "continue" clip starts on the exact last frame of the clip before: its first shot opens on that moment as the clip before ended it (the same framing, the same positions, nothing in the frame that wasn't there), and its steps carry on from there, repeating nothing.
- Write in rich, concrete detail, as many words across the shots as the NOW asks. Call each one by their cast name every time (never "he" or "the man" alone): the video model knows them by name.
- "sound": the ambience and physical sounds through the clip, 1 to 4 sentences (no speech).
- "ends": the clip's last moment: the framing, where each one is and how they stand or sit, what is still in motion (the next clip may start from it).
- "what": the clip in a few words, for the film's map."#;

fn with_notes(prompt: &str) -> String {
    prompt.replace("{MODEL_NOTES}", MODEL_NOTES)
}

// ---------------------------------------------------------------------------------------
// The plan

/// The whole film as planned, start to end.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct FilmPlan {
    #[serde(default)]
    pub story: String,
    #[serde(default)]
    pub style: String,
    #[serde(default)]
    pub cast: Vec<PlanCast>,
    #[serde(default)]
    pub scenes: Vec<PlanScene>,
    /// The script it was laid out from (an older plan had none).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub script: String,
}

/// One of the cast (a person, creature, place or thing): how it looks and sounds.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PlanCast {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub look: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub voice: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PlanScene {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub place: String,
    #[serde(default)]
    pub blocking: String,
    #[serde(default)]
    pub music: String,
    #[serde(default)]
    pub changes: Vec<PlanLook>,
    #[serde(default)]
    pub clips: Vec<PlanClip>,
}

/// A look that changes from a scene on.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PlanLook {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub look: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PlanClip {
    /// Its length: its moments' added up when they have lengths (`settle_plan`).
    #[serde(default)]
    pub seconds: f32,
    #[serde(default)]
    pub join: Join,
    #[serde(default)]
    pub in_view: Vec<String>,
    /// What happens in it: its moments' "do"s, in order (an older plan wrote it whole).
    #[serde(default)]
    pub action: String,
    /// Its lines: its moments' lines, in order (an older plan wrote them so).
    #[serde(default)]
    pub lines: Vec<PlanLine>,
    /// What happens in it, beat by beat, with the lines where they fall.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub moments: Vec<PlanMoment>,
}

/// One beat of a clip: what happens, how long it takes, and the line said in it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PlanMoment {
    /// How long it takes (seconds; 0: not given).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub secs: f32,
    #[serde(default, rename = "do")]
    pub act: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<PlanLine>,
}

fn is_zero(v: &f32) -> bool {
    *v == 0.0
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PlanLine {
    #[serde(default)]
    pub who: String,
    #[serde(default)]
    pub words: String,
}

fn same(a: &str, b: &str) -> bool {
    let (a, b) = (a.trim(), b.trim());
    !a.is_empty() && (a.eq_ignore_ascii_case(b) || same_name(a, b))
}

impl FilmPlan {
    /// Every clip, in order, with its scene's index.
    pub fn clips(&self) -> Vec<(usize, &PlanClip)> {
        self.scenes
            .iter()
            .enumerate()
            .flat_map(|(i, s)| s.clips.iter().map(move |c| (i, c)))
            .collect()
    }

    /// Its length (seconds).
    pub fn secs(&self) -> f32 {
        self.clips().iter().map(|(_, c)| c.seconds.max(0.0)).sum()
    }

    pub fn cast_of(&self, name: &str) -> Option<&PlanCast> {
        self.cast
            .iter()
            .find(|c| c.name.trim().eq_ignore_ascii_case(name.trim()))
            .or_else(|| self.cast.iter().find(|c| same(&c.name, name)))
    }

    /// How `name` looks in scene `scene`: its look at the start, changed by every scene
    /// up to it that changes it.
    pub fn look_at(&self, name: &str, scene: usize) -> String {
        let mut look = self
            .cast_of(name)
            .map(|c| c.look.trim().to_string())
            .unwrap_or_default();
        // A change says what is different from then on (Gemma writes them so, not whole
        // looks: 2026-12-08 "wet from the rain" replaced a whole look), so it's added on.
        let mut now: Vec<&str> = vec![];
        for s in self.scenes.iter().take(scene + 1) {
            for ch in s.changes.iter().filter(|c| same(&c.name, name)) {
                if !ch.look.trim().is_empty() {
                    now.push(ch.look.trim().trim_end_matches('.'));
                }
            }
        }
        if !now.is_empty() {
            if !look.is_empty() && !look.ends_with('.') {
                look.push('.');
            }
            look = format!("{look} Now: {}.", now.join("; "))
                .trim()
                .to_string();
        }
        look
    }
}

/// What a plan must keep to.
#[derive(Clone, Debug, PartialEq)]
pub struct PlanAllow {
    /// The film's (or what's left of it) shortest and longest length (seconds).
    pub shortest: f32,
    pub longest: f32,
    /// A clip's longest length (seconds).
    pub max_secs: f32,
    /// Most clips in one unbroken take.
    pub take_clips: u32,
    /// Every clip after the first continues.
    pub one_take: bool,
    /// Each moment has a length, and a clip's is theirs added up.
    pub paced: bool,
    /// Its first clip may continue the clip before it (planning the rest of a film).
    pub first_cont: bool,
}

/// The film's settings decide every join (one unbroken chain, or never a continue): the
/// plan isn't asked for them, they're set here.
fn joins_fixed(allow: &PlanAllow) -> bool {
    allow.one_take || allow.take_clips.max(1) == 1
}

pub fn settle_joins(plan: &mut FilmPlan, allow: &PlanAllow) {
    if !joins_fixed(allow) {
        return;
    }
    for (i, c) in plan
        .scenes
        .iter_mut()
        .flat_map(|s| s.clips.iter_mut())
        .enumerate()
    {
        c.join = if allow.one_take && (i > 0 || allow.first_cont) {
            Join::Continue
        } else {
            Join::Cut
        };
    }
}

/// A plan as the film takes it: joins the settings decide set, and each clip's lines,
/// action and (paced) length taken from its moments.
pub fn settle_plan(plan: &mut FilmPlan, allow: &PlanAllow) {
    settle_names(plan);
    if allow.paced {
        time_lines(plan);
        split_long_clips(plan, allow);
    }
    settle_joins(plan, allow);
    settle_takes(plan, allow);
    for c in plan.scenes.iter_mut().flat_map(|s| s.clips.iter_mut()) {
        if c.moments.is_empty() {
            continue;
        }
        for m in &mut c.moments {
            // A line with no words (or no one to say it) is no line.
            if let Some(l) = &mut m.line {
                l.words = aloud(&l.words);
            }
            if m.line
                .as_ref()
                .is_some_and(|l| l.who.trim().is_empty() || l.words.is_empty())
            {
                m.line = None;
            }
        }
        c.lines = c.moments.iter().filter_map(|m| m.line.clone()).collect();
        c.action = c
            .moments
            .iter()
            .map(|m| m.act.trim())
            .filter(|a| !a.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        if allow.paced {
            let sum: f32 = c.moments.iter().map(|m| m.secs.max(0.0)).sum();
            c.seconds = (sum * 10.0).round() / 10.0;
        }
    }
}

/// Names as the cast has them (a script's speakers come in capitals), without the stray
/// brackets a list can pick up ("the tablet ],.").
fn settle_names(plan: &mut FilmPlan) {
    let clean = |n: &str| {
        n.trim_matches(|c: char| c.is_whitespace() || "[]{},.;:\"".contains(c))
            .to_string()
    };
    let cast = FilmPlan {
        cast: plan.cast.clone(),
        ..Default::default()
    };
    let named = |n: &mut String| {
        let own = cast.cast_of(n).map(|c| c.name.trim().to_string());
        *n = own.unwrap_or_else(|| {
            let n = clean(n);
            cast.cast_of(&n).map_or(n, |c| c.name.trim().to_string())
        });
    };
    // Told of somewhere in the plan: a name that's neither that nor cast is a slip of the
    // form ("secs1"), and would get a look of its own asked for.
    let mut told = String::new();
    for s in &plan.scenes {
        let _ = write!(told, "{} {} {} ", s.title, s.place, s.blocking);
        for c in &s.clips {
            for m in &c.moments {
                let _ = write!(told, "{} ", m.act);
            }
        }
    }
    let told = told.to_lowercase();
    let known = |n: &str| {
        cast.cast_of(n).is_some()
            || n.to_lowercase()
                .split(|c: char| !c.is_alphanumeric())
                .any(|w| w.chars().count() > 3 && told.contains(w))
    };
    for c in plan.scenes.iter_mut().flat_map(|s| s.clips.iter_mut()) {
        c.in_view.iter_mut().for_each(named);
        let mut seen: Vec<String> = vec![];
        c.in_view.retain(|n| {
            let new = !n.is_empty() && !seen.contains(n) && known(n);
            seen.push(n.clone());
            new
        });
        for m in &mut c.moments {
            if let Some(l) = &mut m.line {
                named(&mut l.who);
            }
        }
    }
}

/// A moment too short for its line runs as long as the line takes to say (a plan sent back
/// for a few of these cost two minutes).
fn time_lines(plan: &mut FilmPlan) {
    let moments = plan
        .scenes
        .iter_mut()
        .flat_map(|s| &mut s.clips)
        .flat_map(|c| &mut c.moments);
    for m in moments {
        if let Some(l) = &m.line {
            let least = words(&aloud(&l.words)) as f32 / WORDS_PER_SEC;
            if m.secs < least {
                m.secs = (least * 2.0).ceil() / 2.0;
            }
        }
    }
}

/// A take that would run past the longest allowed cuts there instead (splitting a long
/// clip can bring that about as well), and a film's first clip has nothing to carry on
/// from. Only the join changes: a whole plan isn't written again for it.
fn settle_takes(plan: &mut FilmPlan, allow: &PlanAllow) {
    let most = allow.take_clips.max(1);
    let mut take = 0u32;
    let clips = plan.scenes.iter_mut().flat_map(|s| s.clips.iter_mut());
    for (i, c) in clips.enumerate() {
        if c.join == Join::Continue && ((i == 0 && !allow.first_cont) || take >= most) {
            c.join = Join::Cut;
        }
        take = if c.join == Join::Continue {
            take + 1
        } else {
            1
        };
    }
}

/// A clip whose moments run longer than a clip can is split between its moments, the
/// rest carrying straight on from it (its content and order as written: 2026-12-08, a
/// plan sent back for this cost five minutes).
fn split_long_clips(plan: &mut FilmPlan, allow: &PlanAllow) {
    let most = allow.max_secs + 0.25;
    for s in &mut plan.scenes {
        let mut out: Vec<PlanClip> = vec![];
        for c in std::mem::take(&mut s.clips) {
            let total: f32 = c.moments.iter().map(|m| m.secs.max(0.0)).sum();
            if total <= most || c.moments.len() < 2 {
                out.push(c);
                continue;
            }
            let base = PlanClip {
                moments: vec![],
                ..c.clone()
            };
            let rest = PlanClip {
                join: if allow.take_clips.max(1) == 1 && !allow.one_take {
                    Join::Cut
                } else {
                    Join::Continue
                },
                ..base.clone()
            };
            let mut part = base;
            let mut secs = 0.0f32;
            for m in c.moments {
                let t = m.secs.max(0.0);
                if !part.moments.is_empty() && secs + t > most {
                    out.push(std::mem::replace(&mut part, rest.clone()));
                    secs = 0.0;
                }
                secs += t;
                part.moments.push(m);
            }
            out.push(part);
        }
        s.clips = out;
    }
}

///
/// `lines`: the script's, which its moments name by number.
pub fn parse_plan(reply: &str, lines: &[PlanLine]) -> Result<FilmPlan, String> {
    let t = reply.trim();
    let start = t.find('{').ok_or("no JSON object in reply")?;
    let end = t.rfind('}').ok_or("no JSON object in reply")?;
    let mut v: Value =
        serde_json::from_str(&t[start..=end]).map_err(|e| format!("bad plan JSON: {e}"))?;
    let mut said = std::collections::HashSet::new();
    let of = |v: &mut Value, key: &str| match v.get_mut(key) {
        Some(Value::Array(a)) => std::mem::take(a),
        _ => vec![],
    };
    let mut scenes = of(&mut v, "scenes");
    for s in &mut scenes {
        let mut clips = of(s, "clips");
        for c in &mut clips {
            let mut moments = of(c, "moments");
            for m in &mut moments {
                let Some(n) = m.get("line").and_then(Value::as_u64) else {
                    continue;
                };
                // 0: no one speaks. A line is said once.
                let line = (n as usize)
                    .checked_sub(1)
                    .and_then(|i| lines.get(i))
                    .filter(|_| said.insert(n));
                m["line"] = json!(line);
            }
            if c.is_object() {
                c["moments"] = json!(moments);
            }
        }
        if s.is_object() {
            s["clips"] = json!(clips);
        }
    }
    if v.is_object() {
        v["scenes"] = json!(scenes);
    }
    let out: FilmPlan = serde_json::from_value(v).map_err(|e| format!("bad plan JSON: {e}"))?;
    if out.clips().is_empty() {
        return Err("a plan needs its scenes and their clips".into());
    }
    Ok(out)
}

/// Which rules a clip or plan broke (for diagnostics: kinds only, never content) and what
/// to fix.
#[derive(Clone, Debug, PartialEq)]
pub struct Fix {
    pub kinds: Vec<&'static str>,
    pub text: String,
}

fn fix_of(found: Vec<(&'static str, String)>) -> Option<Fix> {
    (!found.is_empty()).then(|| Fix {
        kinds: found.iter().map(|(k, _)| *k).collect(),
        text: found
            .into_iter()
            .map(|(_, t)| t)
            .collect::<Vec<_>>()
            .join("; "),
    })
}

fn words(s: &str) -> usize {
    s.split_whitespace().count()
}

/// A speaker's name on a row of its own, as screenplays have it ("ANSELM:", "PRIYA
/// (quietly)"), its line in the rows under it.
fn speaker_row(row: &str) -> Option<String> {
    let bare = aloud(row);
    let who = bare.strip_suffix(':').unwrap_or(&bare).trim();
    let named = who.chars().any(char::is_alphabetic)
        && !who.chars().any(char::is_lowercase)
        && words(who) <= 5
        && !who.contains(':')
        && !who.ends_with(['.', '!', '?', ',']);
    (named && !heading(who)).then(|| who.to_string())
}

/// A scene heading or a cut, not a speaker.
fn heading(row: &str) -> bool {
    let first = row.split(|c: char| !c.is_alphanumeric()).next();
    ["INT", "EXT", "SCENE", "CUT", "FADE"]
        .iter()
        .any(|h| first == Some(h))
}

/// A script with each spoken line on one row ("RUTH: We go."), however it was laid out
/// (2026-12-22: names on rows of their own, and the plan's film came out silent).
fn one_row_lines(script: &str) -> String {
    let mut out: Vec<String> = vec![];
    let mut rows = script.lines().peekable();
    while let Some(row) = rows.next() {
        let next_is_text = |r: Option<&&str>| r.is_some_and(|r| !r.trim().is_empty());
        if speaker_row(row).is_some() && next_is_text(rows.peek()) {
            let mut said = vec![];
            while next_is_text(rows.peek()) && rows.peek().is_some_and(|r| spoken_row(r).is_none())
            {
                said.push(rows.next().unwrap_or_default().trim());
            }
            let who = row.trim().replace("**", "");
            let line = format!("{}: {}", who.trim_end_matches(':'), said.join(" "));
            // Only directions under it: as it was.
            if spoken_row(&line).is_some() {
                out.push(line);
            } else {
                out.push(row.to_string());
                out.extend(said.into_iter().map(String::from));
            }
        } else {
            out.push(row.to_string());
        }
    }
    out.join("\n")
}

/// A script's row that is spoken ("RUTH: They're not coming back."): who, and the words.
fn spoken_row(row: &str) -> Option<PlanLine> {
    let (who, said) = row.trim().split_once(':')?;
    let (who, said) = (aloud(who), aloud(said));
    let quoted = said.starts_with(['"', '\u{201c}']);
    let named = !who.is_empty() && words(&who) <= 5 && !who.chars().any(char::is_lowercase);
    if said.is_empty()
        || heading(&who)
        || !(named || (quoted && words(&who) <= 5 && !who.is_empty()))
    {
        return None;
    }
    let said = if quoted {
        said.trim_matches(['"', '\u{201c}', '\u{201d}']).to_string()
    } else {
        said
    };
    Some(PlanLine { who, words: said })
}

/// A script's spoken lines, in order. The plan gives them to its moments by number (from
/// 1), so they stay word for word (2026-12-22: asked to copy them, a plan left out all
/// eleven, and again when each moment had to say whether anyone speaks).
pub fn spoken(script: &str) -> Vec<PlanLine> {
    script.lines().filter_map(spoken_row).collect()
}

/// The script with its spoken lines numbered.
fn numbered(script: &str) -> String {
    let mut n = 0;
    script
        .trim()
        .lines()
        .map(|l| {
            if spoken_row(l).is_some() {
                n += 1;
                format!("[{n}] {}\n", l.trim())
            } else {
                format!("{l}\n")
            }
        })
        .collect()
}

/// Has the plan left out more of its script's spoken lines than it kept? Which, to put back.
pub fn lost_lines(plan: &FilmPlan, script: &str) -> Option<Fix> {
    let set = |t: &str| -> std::collections::HashSet<String> {
        t.split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .map(str::to_lowercase)
            .collect()
    };
    let kept: Vec<_> = plan
        .clips()
        .iter()
        .flat_map(|(_, c)| {
            let moments = c.moments.iter().filter_map(|m| m.line.as_ref());
            c.lines.iter().chain(moments).map(|l| set(&l.words))
        })
        .collect();
    let lines = spoken(script);
    let lost: Vec<String> = lines
        .iter()
        .enumerate()
        .filter(|(_, l)| {
            let said = set(&l.words);
            !kept
                .iter()
                .any(|k| k.intersection(&said).count() * 2 >= said.len())
        })
        .map(|(i, l)| format!("[{}] {}: \"{}\"", i + 1, l.who, l.words))
        .collect();
    (lost.len() * 2 > lines.len()).then(|| Fix {
        kinds: vec!["lines"],
        text: format!(
            "the script's spoken lines are missing; give each one to a moment, its number as that moment's \"line\": {}",
            lost.join(" / ")
        ),
    })
}

/// Who is in a plan's clips without a cast entry (asked for on its own, see `cast_chat`:
/// 2026-12-22, a plan sent back whole for one passer-by cost seven minutes).
pub fn uncast(plan: &FilmPlan) -> Vec<String> {
    let mut unknown: Vec<String> = vec![];
    for (_, c) in &plan.clips() {
        for n in c.in_view.iter().chain(c.lines.iter().map(|l| &l.who)) {
            if !n.trim().is_empty()
                && plan.cast_of(n).is_none()
                && !unknown.iter().any(|u| u.eq_ignore_ascii_case(n.trim()))
            {
                unknown.push(n.trim().to_string());
            }
        }
    }
    unknown
}

/// The turn that writes the cast entries a plan left out.
pub fn cast_chat(plan: &FilmPlan, missing: &[String]) -> Chat {
    let system = with_notes(PLAN_PROMPT);
    Chat {
        sys: hash_text(&system),
        system,
        history: vec![],
        user: format!(
            "# YOUR PLAN\n{}\nIn its clips but not in its \"cast\": {}. Write a cast entry for each of them (\"name\" exactly as here, \"look\", \"voice\"), and only for them, as JSON.\n",
            plan_text(plan, 0),
            missing.join(", ")
        ),
    }
}

pub fn cast_schema(missing: &[String]) -> Value {
    let mut v = json!({
        "type": "object",
        "properties": {"cast": {
            "type": "array",
            "minItems": missing.len(),
            "maxItems": missing.len(),
            "items": {
                "type": "object",
                "properties": {
                    "name": {"enum": missing},
                    "look": {"type": "string", "minLength": 1, "maxLength": 700},
                    "voice": {"type": "string", "maxLength": 240},
                },
                "required": ["name", "look", "voice"],
            },
        }},
        "required": ["cast"],
    });
    close_objects(&mut v);
    v["x-guidance"] = compact();
    v
}

pub fn parse_cast(reply: &str) -> Result<Vec<PlanCast>, String> {
    #[derive(Deserialize)]
    struct Out {
        cast: Vec<PlanCast>,
    }
    let t = reply.trim();
    let start = t.find('{').ok_or("no JSON object in reply")?;
    let end = t.rfind('}').ok_or("no JSON object in reply")?;
    serde_json::from_str::<Out>(t.get(start..=end).unwrap_or_default())
        .map(|o| o.cast)
        .map_err(|e| format!("bad cast JSON: {e}"))
}

/// The rules a well-formed plan can still break (`None`: none broken), all structural:
/// its length, its takes, and speech that fits its clips.
pub fn check_plan(plan: &FilmPlan, allow: &PlanAllow) -> Option<Fix> {
    let mut found = vec![];
    let clips = plan.clips();
    let total = plan.secs();
    // (Too short isn't the plan's to mend: it only lays out what the script has. See
    // `short_of`.)
    let slack = LENGTH_SLACK.max(LENGTH_SLACK_SHARE * allow.longest);
    if total > allow.longest + slack {
        found.push((
            "length",
            format!(
                "its clips add up to {} s, but the film runs {} to {} s: cut or shorten clips so the story fits that, still ending with its last clip",
                total.round(),
                allow.shortest.round(),
                allow.longest.round()
            ),
        ));
    }
    let mut take = 0u32;
    let mut long_take = None;
    let mut cut_in_take = None;
    for (i, (_, c)) in clips.iter().enumerate() {
        let cont = c.join == Join::Continue && (i > 0 || allow.first_cont);
        take = if cont { take + 1 } else { 1 };
        if take > allow.take_clips.max(1) && long_take.is_none() {
            long_take = Some(i + 1);
        }
        if allow.one_take && i > 0 && !cont && cut_in_take.is_none() {
            cut_in_take = Some(i + 1);
        }
    }
    if let Some(i) = long_take {
        found.push((
            "take",
            format!(
                "clip {i} makes a take of more than {} clips: cut there or before",
                allow.take_clips.max(1)
            ),
        ));
    }
    if let Some(i) = cut_in_take {
        found.push((
            "one_take",
            format!("clip {i} cuts, but the film is one unbroken chain: every clip after the first continues"),
        ));
    }
    if let Some((_, c)) = clips.first()
        && c.join == Join::Continue
        && !allow.first_cont
    {
        found.push(("first_cut", "the first clip is a cut".into()));
    }
    let crowded: Vec<String> = clips
        .iter()
        .enumerate()
        .filter(|(_, (_, c))| {
            let said: usize = c.lines.iter().map(|l| words(&l.words)).sum();
            said as f32 > WORDS_PER_SEC * c.seconds.max(CLIP_MIN) + 2.0
        })
        .map(|(i, _)| (i + 1).to_string())
        .collect();
    if !crowded.is_empty() {
        found.push((
            "speech",
            format!(
                "clip{} {} {} more words than {} seconds hold (about {} a second): say less or give it more clips",
                if crowded.len() == 1 { "" } else { "s" },
                crowded.join(", "),
                if crowded.len() == 1 { "has" } else { "have" },
                if crowded.len() == 1 { "its" } else { "their" },
                WORDS_PER_SEC
            ),
        ));
    }
    if allow.paced {
        // A clip runs as long as its moments: more than a clip can be is split.
        let long: Vec<String> = clips
            .iter()
            .enumerate()
            .filter(|(_, (_, c))| c.seconds > allow.max_secs + 0.25)
            .map(|(i, (_, c))| format!("clip {} ({} s)", i + 1, secs(c.seconds)))
            .collect();
        if !long.is_empty() {
            found.push((
                "clip_length",
                format!(
                    "a clip runs as long as its moments add up to, at most {} s, but {} {} longer: split it into two clips between moments, or shorten its moments",
                    secs(allow.max_secs),
                    long.join(", "),
                    if long.len() == 1 { "is" } else { "are" }
                ),
            ));
        }
        // Each line has the time to be said in its moment.
        let rushed: Vec<String> = clips
            .iter()
            .enumerate()
            .flat_map(|(i, (_, c))| {
                c.moments.iter().filter_map(move |m| {
                    let l = m.line.as_ref()?;
                    let w = words(&l.words);
                    (w as f32 > WORDS_PER_SEC * m.secs.max(0.0) + 1.0).then(|| {
                        format!(
                            "clip {}: {}'s {w} words in {} s",
                            i + 1,
                            l.who.trim(),
                            secs(m.secs)
                        )
                    })
                })
            })
            .take(6)
            .collect();
        if !rushed.is_empty() {
            found.push((
                "pace",
                format!(
                    "lines said faster than about {} words a second: {}. Give each its moment's time (or fewer words)",
                    WORDS_PER_SEC,
                    rushed.join("; ")
                ),
            ));
        }
    }
    fix_of(found)
}

///
/// `lines`: how many spoken lines its script has (0: the plan writes its own).
pub fn plan_schema(allow: &PlanAllow, lines: usize) -> Value {
    let s = |max: usize| json!({"type": "string", "maxLength": max});
    let said = |max: usize| json!({"type": "string", "minLength": 1, "maxLength": max});
    // Room for the film at a third of the longest clip each (and a bit).
    let most = ((allow.longest / (allow.max_secs / 3.0).max(CLIP_MIN)).ceil() as u32).clamp(1, 120);
    // Asked of every moment (nobody speaks: 0, or null).
    let line = if lines > 0 {
        json!({"enum": (0..=lines).collect::<Vec<_>>()})
    } else {
        json!({"anyOf": [
            {
                "type": "object",
                "properties": {"who": said(60), "words": said(400)},
                "required": ["who", "words"],
            },
            {"type": "null"},
        ]})
    };
    let moment = json!({
        "type": "object",
        "properties": {
            "secs": {"type": "number", "minimum": 0.5, "maximum": allow.max_secs.min(MOMENT_MAX)},
            "do": s(400),
            "line": line,
        },
        "required": ["secs", "do", "line"],
    });
    let clip = json!({
        "type": "object",
        "properties": {
            "seconds": {"type": "number", "minimum": CLIP_MIN, "maximum": allow.max_secs},
            "join": {"enum": ["cut", "continue"]},
            "in_view": {"type": "array", "maxItems": 10, "items": said(60)},
            "moments": {"type": "array", "minItems": 1, "maxItems": 12, "items": moment},
        },
        "required": ["seconds", "join", "in_view", "moments"],
    });
    let mut v = json!({
        "type": "object",
        "properties": {
            "story": said(2000),
            "style": said(400),
            "cast": {
                "type": "array",
                "minItems": 1,
                "maxItems": 16,
                "items": {
                    "type": "object",
                    "properties": {"name": said(60), "look": said(700), "voice": s(240)},
                    "required": ["name", "look", "voice"],
                },
            },
            "scenes": {
                "type": "array",
                "minItems": 1,
                "maxItems": most,
                "items": {
                    "type": "object",
                    "properties": {
                        "title": said(80),
                        "place": said(700),
                        "blocking": said(500),
                        "music": said(300),
                        "changes": {
                            "type": "array",
                            "maxItems": 8,
                            "items": {
                                "type": "object",
                                "properties": {"name": said(60), "look": said(700)},
                                "required": ["name", "look"],
                            },
                        },
                        "clips": {
                            "type": "array",
                            "minItems": 1,
                            "maxItems": most,
                            "items": clip,
                        },
                    },
                    "required": ["title", "place", "blocking", "music", "changes", "clips"],
                },
            },
        },
        "required": ["story", "style", "cast", "scenes"],
    });
    // What the settings decide isn't asked: the joins (one unbroken chain, or never a
    // continue); a clip's length when its moments' lengths add up to it, else theirs.
    let clip = &mut v["properties"]["scenes"]["items"]["properties"]["clips"]["items"];
    let unask = |obj: &mut Value, key: &str| {
        if let Some(p) = obj["properties"].as_object_mut() {
            p.remove(key);
        }
        if let Some(r) = obj["required"].as_array_mut() {
            r.retain(|x| x != key);
        }
    };
    if joins_fixed(allow) {
        unask(clip, "join");
    }
    if allow.paced {
        unask(clip, "seconds");
    } else {
        unask(&mut clip["properties"]["moments"]["items"], "secs");
    }
    close_objects(&mut v);
    v["x-guidance"] = compact();
    v
}

/// The plan as the clip turns read it, its clips numbered from `start` + 1.
/// A moment as one line: "(2 s) Jonas turns. Jonas: \"Who's there?\"".
pub fn moment_line(m: &PlanMoment) -> String {
    let mut out = String::new();
    if m.secs > 0.0 {
        let _ = write!(out, "({} s) ", secs(m.secs));
    }
    out.push_str(m.act.trim());
    if let Some(l) = &m.line {
        if !out.is_empty() && !out.ends_with(' ') {
            out.push(' ');
        }
        let _ = write!(out, "{}: \"{}\"", l.who.trim(), l.words.trim());
    }
    out.trim().to_string()
}

pub fn plan_text(plan: &FilmPlan, start: usize) -> String {
    plan_text_at(plan, start, None)
}

/// The whole plan for the reader's notes: as the storyteller has it, with clip `here`
/// (counted from the film's start, from 1) marked.
pub fn plan_text_at(plan: &FilmPlan, start: usize, here: Option<usize>) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "Story: {}", plan.story.trim());
    let _ = writeln!(out, "Style: {}", plan.style.trim());
    out.push_str("Cast:\n");
    for c in &plan.cast {
        let _ = write!(out, "- {}: {}", c.name.trim(), c.look.trim());
        if !c.voice.trim().is_empty() {
            let _ = write!(out, " Voice: {}", c.voice.trim());
        }
        out.push('\n');
    }
    let mut n = start;
    let mut at = 0.0f32;
    for s in &plan.scenes {
        let _ = writeln!(out, "Scene \"{}\": {}", s.title.trim(), s.place.trim());
        let _ = writeln!(out, "  Blocking: {}", s.blocking.trim());
        let _ = writeln!(out, "  Music: {}", s.music.trim());
        for ch in &s.changes {
            let _ = writeln!(out, "  From here {}: {}", ch.name.trim(), ch.look.trim());
        }
        for c in &s.clips {
            n += 1;
            let join = match c.join {
                Join::Cut => "cut",
                Join::Continue => "continue",
            };
            if here == Some(n) {
                out.push_str("  >>> This clip:\n");
            }
            if c.moments.is_empty() {
                let _ = writeln!(
                    out,
                    "  Clip {n} [{join}, {} s]: in view {}. {}",
                    secs(c.seconds),
                    c.in_view.join(", "),
                    c.action.trim()
                );
                for l in &c.lines {
                    let _ = writeln!(out, "    {}: \"{}\"", l.who.trim(), l.words.trim());
                }
            } else {
                let _ = writeln!(
                    out,
                    "  Clip {n} [{join}, {} s]: in view {}.",
                    secs(c.seconds),
                    c.in_view.join(", ")
                );
                for m in &c.moments {
                    let _ = writeln!(out, "    - {}", moment_line(m));
                }
            }
            at += c.seconds;
        }
    }
    let _ = writeln!(out, "(Clips {}-{n}, {} in all.)", start + 1, mmss(at));
    out
}

// ---------------------------------------------------------------------------------------
// A clip

/// What the next clip may do.
#[derive(Clone, Debug, PartialEq)]
pub struct Allow {
    /// It may continue the take before (else it must cut).
    pub cont: bool,
    /// Its longest length (seconds).
    pub max_secs: f32,
}

/// What a clip's turn must keep to.
#[derive(Clone, Debug, PartialEq)]
pub struct ClipAllow {
    /// Its length (seconds, from the plan).
    pub seconds: f32,
    /// Most shots in it.
    pub shots: u32,
    /// The cast's names (empty: any).
    pub names: Vec<String>,
    /// The lines the plan gives it.
    pub lines: Vec<PlanLine>,
}

/// One clip as the LLM writes it out.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ClipOut {
    #[serde(default)]
    pub shots: Vec<Shot>,
    #[serde(default)]
    pub sound: String,
    #[serde(default)]
    pub ends: String,
    #[serde(default)]
    pub what: String,
}

/// A shot of a clip: from its cut ("at", seconds into the clip) to the next.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Shot {
    #[serde(default)]
    pub at: f32,
    #[serde(default)]
    pub in_view: Vec<String>,
    /// Its framing and camera, and the picture at its first moment.
    #[serde(default)]
    pub opens: String,
    #[serde(default)]
    pub steps: Vec<Step>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Step {
    #[serde(rename = "do", default)]
    pub act: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<Said>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Said {
    #[serde(default)]
    pub who: String,
    #[serde(default)]
    pub how: String,
    #[serde(default)]
    pub words: String,
}

/// A clip as written, with what its prompt takes from the plan: kept on its beat, the
/// video prompt is made from it (and made again with the references it goes with).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ClipText {
    #[serde(default)]
    pub style: String,
    /// What happens (the plan's action for it).
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub shots: Vec<Shot>,
    #[serde(default)]
    pub sound: String,
    #[serde(default)]
    pub music: String,
    #[serde(default)]
    pub ends: String,
    /// Each one in it: their look as of this clip and their voice (from the plan).
    #[serde(default)]
    pub cast: Vec<PlanCast>,
    /// Its length (seconds).
    #[serde(default)]
    pub seconds: f32,
    /// A clip carrying on: how the clip before ended (its own "ends"), what its first
    /// frame shows.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub opens_on: String,
}

impl ClipText {
    /// Who speaks in it, in the order they first do.
    pub fn speakers(&self) -> Vec<String> {
        let mut out: Vec<String> = vec![];
        for st in self.shots.iter().flat_map(|s| &s.steps) {
            if let Some(l) = &st.line {
                let who = l.who.trim();
                if !who.is_empty()
                    && !l.words.trim().is_empty()
                    && !out.iter().any(|o| same(o, who))
                {
                    out.push(who.to_string());
                }
            }
        }
        out
    }

    /// Everyone in it, in the order they first show (in view, or speaking).
    pub fn in_view(&self) -> Vec<String> {
        let mut out: Vec<String> = vec![];
        for s in &self.shots {
            let said = s
                .steps
                .iter()
                .filter_map(|st| st.line.as_ref().map(|l| &l.who));
            for n in s.in_view.iter().chain(said) {
                if !n.trim().is_empty() && !out.iter().any(|o| same(o, n)) {
                    out.push(n.trim().to_string());
                }
            }
        }
        out
    }

    /// The clip in words, names and all (for the storyteller's next turn).
    pub fn plain(&self) -> String {
        let mut out = String::new();
        for (i, s) in self.shots.iter().enumerate() {
            let _ = write!(
                out,
                "Shot {} at {} s: {}",
                i + 1,
                secs(s.at),
                s.opens.trim()
            );
            for st in &s.steps {
                let _ = write!(out, " {}", st.act.trim());
                if let Some(l) = &st.line {
                    let _ = write!(
                        out,
                        " {} ({}): \"{}\"",
                        l.who.trim(),
                        l.how.trim(),
                        l.words.trim()
                    );
                }
            }
            out.push('\n');
        }
        let _ = writeln!(out, "Sound: {}", self.sound.trim());
        let _ = write!(out, "It ends on: {}", self.ends.trim());
        out
    }
}

/// A line's words as said aloud: directions in brackets aren't ("(heavy breathing)", a
/// goat's "(sound of chewing)": the video model would say them). Empty: no words left.
fn aloud(words: &str) -> String {
    let mut out = String::new();
    let mut until = None;
    for c in words.chars() {
        match (until, c) {
            (Some(u), c) if c == u => until = None,
            (Some(_), _) => {}
            (None, '(') => until = Some(')'),
            (None, '[') => until = Some(']'),
            (None, '*') => {}
            (None, c) => out.push(c),
        }
    }
    if out.chars().any(char::is_alphanumeric) {
        out.split_whitespace().collect::<Vec<_>>().join(" ")
    } else {
        String::new()
    }
}

/// How a line is said, without what only repeats the speaker's voice in general (their
/// reference, or its description, gives that already).
fn manner(how: &str, voice: &str) -> String {
    let split = |t: &str| -> Vec<String> {
        t.split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .map(str::to_lowercase)
            .collect()
    };
    let known = split(voice);
    how.trim()
        .trim_end_matches(['.', ','])
        .split(',')
        .map(str::trim)
        .filter(|p| split(p).iter().any(|w| !known.contains(w)))
        .collect::<Vec<_>>()
        .join(", ")
}

/// A shot's opening as it goes on from "the shot cuts to".
fn cuts_to(opens: &str) -> String {
    let t = opens.trim();
    for a in ["A ", "An ", "The "] {
        if let Some(rest) = t.strip_prefix(a) {
            return format!("{}{rest}", a.to_lowercase());
        }
    }
    t.to_string()
}

/// Parse a reply, tolerating code fences and leading prose.
pub fn parse(reply: &str) -> Result<ClipOut, String> {
    let t = reply.trim();
    let start = t.find('{').ok_or("no JSON object in reply")?;
    let end = t.rfind('}').ok_or("no JSON object in reply")?;
    let mut out: ClipOut =
        serde_json::from_str(&t[start..=end]).map_err(|e| format!("bad clip JSON: {e}"))?;
    // A line with no words in it (Gemma fills a step's "line" with "." and "n/a" when no
    // one speaks) is no line: rendered, it would have the video model say something.
    for st in out.shots.iter_mut().flat_map(|s| &mut s.steps) {
        if let Some(l) = &mut st.line {
            l.words = aloud(&l.words);
        }
        if st.line.as_ref().is_some_and(|l| l.words.is_empty()) {
            st.line = None;
        }
    }
    if out.shots.is_empty()
        || out
            .shots
            .iter()
            .all(|s| s.opens.trim().is_empty() && s.steps.iter().all(|st| st.act.trim().is_empty()))
    {
        return Err("a clip needs its shots".into());
    }
    Ok(out)
}

/// The rules a well-formed clip can still break (`None`: none broken), all structural:
/// its shots in order inside its length, speech that fits it, whoever speaks in view, and
/// enough written to paint it.
pub fn check(out: &ClipOut, allow: &ClipAllow) -> Option<Fix> {
    let mut found = vec![];
    const SLACK: f32 = 0.25;
    let mut steady = out.shots.first().is_some_and(|s| s.at.abs() <= SLACK);
    let mut at = -1.0f32;
    for s in &out.shots {
        if s.at <= at || s.at > allow.seconds - 0.5 {
            steady = false;
        }
        at = s.at;
    }
    if !steady {
        found.push((
            "shots",
            format!(
                "its shots must start at 0 and each next one later, all before {} s",
                secs(allow.seconds)
            ),
        ));
    }
    let said: usize = out
        .shots
        .iter()
        .flat_map(|s| &s.steps)
        .filter_map(|st| st.line.as_ref())
        .map(|l| words(&l.words))
        .sum();
    if said as f32 > WORDS_PER_SEC * allow.seconds + 2.0 {
        found.push((
            "speech",
            format!(
                "its lines have {said} words, more than {} seconds hold (about {} a second): keep what fits",
                secs(allow.seconds),
                WORDS_PER_SEC
            ),
        ));
    }
    let unseen: Vec<String> = out
        .shots
        .iter()
        .flat_map(|s| {
            s.steps
                .iter()
                .filter_map(|st| st.line.as_ref())
                .filter(|l| !s.in_view.iter().any(|v| same(v, &l.who)))
                .map(|l| l.who.trim().to_string())
        })
        .collect();
    if !unseen.is_empty() {
        found.push((
            "speaker_not_in_view",
            format!(
                "{} speak{} in a shot without being in its \"in_view\" (heard counts)",
                unseen.join(", "),
                if unseen.len() == 1 { "s" } else { "" }
            ),
        ));
    }
    // Each one the plan has speak here speaks (2026-12-08: a planned line came out as
    // "he answers", no words, so the video model had nothing to say).
    let spoken: Vec<&str> = out
        .shots
        .iter()
        .flat_map(|s| &s.steps)
        .filter_map(|st| st.line.as_ref())
        .map(|l| l.who.as_str())
        .collect();
    let missing: Vec<String> = allow
        .lines
        .iter()
        .filter(|l| !l.words.trim().is_empty() && !spoken.iter().any(|w| same(w, &l.who)))
        .map(|l| format!("{} (\"{}\")", l.who.trim(), l.words.trim()))
        .collect();
    if !missing.is_empty() {
        found.push((
            "lines",
            format!(
                "the plan's lines here are missing: {}. Give each as a step's \"line\" (who, how, the exact words)",
                missing.join(", ")
            ),
        ));
    }
    let written: usize = out
        .shots
        .iter()
        .map(|s| words(&s.opens) + s.steps.iter().map(|st| words(&st.act)).sum::<usize>())
        .sum();
    let least = (DETAIL_PER_SEC * allow.seconds) as usize;
    let aim = (AIM_PER_SEC * allow.seconds).round();
    if written < least {
        found.push((
            "detail",
            format!(
                "it is written in {written} words: write it out in far more detail (at least {least}, aiming for {aim}): each one's place in the frame, movements, expressions and gaze, the camera, the light"
            ),
        ));
    }
    fix_of(found)
}

pub fn schema(allow: &ClipAllow) -> Value {
    let said = |max: usize| json!({"type": "string", "minLength": 1, "maxLength": max});
    let name = if allow.names.is_empty() {
        said(60)
    } else {
        json!({"enum": allow.names})
    };
    let at = json!({"type": "number", "minimum": 0, "maximum": allow.seconds});
    let mut v = json!({
        "type": "object",
        "properties": {
            "shots": {
                "type": "array",
                "minItems": 1,
                "maxItems": allow.shots.max(1),
                "items": {
                    "type": "object",
                    "properties": {
                        "at": at,
                        "in_view": {"type": "array", "maxItems": 10, "items": name},
                        "opens": said(1500),
                        "steps": {
                            "type": "array",
                            "minItems": 1,
                            "maxItems": 14,
                            "items": {
                                "type": "object",
                                "properties": {
                                    "do": said(800),
                                    "line": {
                                        "type": "object",
                                        "properties": {
                                            "who": name,
                                            "how": said(160),
                                            "words": said(400),
                                        },
                                        "required": ["who", "how", "words"],
                                    },
                                },
                                "required": ["do"],
                            },
                        },
                    },
                    "required": ["at", "in_view", "opens", "steps"],
                },
            },
            "sound": said(700),
            "ends": said(800),
            "what": said(200),
        },
        "required": ["shots", "sound", "ends", "what"],
    });
    close_objects(&mut v);
    v["x-guidance"] = compact();
    v
}

// ---------------------------------------------------------------------------------------
// The video prompt

/// What goes to the video model with a clip, by label.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Labels {
    /// It starts from the clip before's last frame, given as this picture ("<Picture 1>").
    pub frame: Option<String>,
    /// One of the cast's reference pictures: (name, label, what it gives in the author's
    /// words, or "").
    pub pictures: Vec<(String, String, String)>,
    /// A voice: (name, label).
    pub voices: Vec<(String, String)>,
}

fn stamp(secs: f32) -> String {
    let ms = (secs.max(0.0) * 1000.0).round() as u64;
    format!(
        "{:02}:{:02}.{:03}",
        ms / 60_000,
        (ms / 1000) % 60,
        ms % 1000
    )
}

/// The clip's video prompt, in the video model's own format.
pub fn render(t: &ClipText, labels: &Labels) -> String {
    // Each one in it: a subject; each one who speaks: a speaker id, in the order they do.
    let cast = t.in_view();
    let subject = |n: &str| -> Option<String> {
        cast.iter()
            .position(|c| same(c, n))
            .map(|i| format!("<Subject {}>", i + 1))
    };
    let speakers = t.speakers();
    let sid = |n: &str| {
        speakers
            .iter()
            .position(|s| same(s, n))
            .map(|i| format!("(S{})", i + 1))
    };
    let picture_of = |n: &str| labels.pictures.iter().find(|(p, _, _)| same(p, n));
    let voice_of = |n: &str| {
        labels
            .voices
            .iter()
            .find(|(p, _)| same(p, n))
            .map(|(_, l)| l)
    };
    let look_of = |n: &str| -> (String, String) {
        t.cast
            .iter()
            .find(|c| same(&c.name, n))
            .map(|c| (c.look.trim().to_string(), c.voice.trim().to_string()))
            .unwrap_or_default()
    };
    let mut defs: Vec<String> = vec![];
    if let Some(f) = &labels.frame {
        let on = t.opens_on.trim().trim_end_matches('.');
        defs.push(if on.is_empty() {
            format!("{f} is the first frame of [Shot 1].")
        } else {
            format!("{f} is the first frame of [Shot 1], showing {on}.")
        });
    }
    for (i, n) in cast.iter().enumerate() {
        let (look, _) = look_of(n);
        let mut d = match picture_of(n) {
            Some((_, pic, gives)) if !gives.trim().is_empty() => format!(
                "<Subject {}> is {n}, from {pic} ({}).",
                i + 1,
                gives.trim().trim_end_matches('.')
            ),
            Some((_, pic, _)) => format!("<Subject {}> is {n} as shown in {pic}.", i + 1),
            None => format!("<Subject {}> is {n}.", i + 1),
        };
        if !look.is_empty() {
            let _ = write!(d, " {}", look.trim_end_matches('.').to_string() + ".");
        }
        defs.push(d);
    }
    for (n, l) in &labels.voices {
        if let (Some(s), Some(id)) = (subject(n), sid(n)) {
            defs.push(format!("{l} is the voice-timbre reference for {s} {id}."));
        }
    }
    let mut kinds: Vec<&str> = vec![];
    if labels.frame.is_some() {
        kinds.push("keyframe completion");
    }
    if !labels.pictures.is_empty() {
        kinds.push("reference generation");
    }
    if !labels.voices.is_empty() {
        kinds.push("audio reference");
    }
    if kinds.is_empty() {
        kinds.push("reference generation");
    }
    let summary = match &labels.frame {
        Some(f) => format!(
            "[{}] The target video starts exactly from {f} and continues the same shot: {}",
            kinds.join(" + "),
            t.summary.trim()
        ),
        None => format!("[{}] {}", kinds.join(" + "), t.summary.trim()),
    };
    // Where each one shows.
    let shots_of = |n: &str| -> Vec<String> {
        t.shots
            .iter()
            .enumerate()
            .filter(|(_, s)| {
                s.in_view.iter().any(|v| same(v, n))
                    || s.steps
                        .iter()
                        .any(|st| st.line.as_ref().is_some_and(|l| same(&l.who, n)))
            })
            .map(|(i, _)| format!("[Shot {}]", i + 1))
            .collect()
    };
    let mut keep: Vec<String> = vec![];
    if let Some(f) = &labels.frame {
        keep.push(format!("{f} ([Shot 1] first frame): fully_preserved."));
    }
    for n in &cast {
        if let (Some(s), Some((_, pic, gives))) = (subject(n), picture_of(n)) {
            let what = match gives.trim() {
                "" => format!("as in {pic}"),
                g => format!("{} from {pic}", g.trim_end_matches('.')),
            };
            let shots = shots_of(n);
            let shots = if shots.is_empty() {
                "[Shot 1]".to_string()
            } else {
                shots.join(", ")
            };
            keep.push(format!(
                "{s} (appears in {shots}): fully_preserved - {what}."
            ));
        }
    }
    for (n, l) in &labels.voices {
        if let Some(s) = subject(n) {
            keep.push(format!("{l}: reference - the voice timbre of {s}."));
        }
    }
    // The shots, in order.
    let mut said_before: Vec<String> = vec![];
    let mut desc = String::new();
    if !t.style.trim().is_empty() {
        let _ = writeln!(desc, "{}", t.style.trim());
    }
    for (i, s) in t.shots.iter().enumerate() {
        let mut body = String::new();
        if i == 0 {
            body.push_str("[Shot 1] ");
            if let Some(f) = &labels.frame {
                let _ = write!(body, "The shot begins from {f}. ");
            }
        } else {
            let _ = write!(
                body,
                "[Shot {}] At {}, the shot cuts to ",
                i + 1,
                stamp(s.at)
            );
        }
        if i == 0 {
            body.push_str(s.opens.trim());
        } else {
            body.push_str(&cuts_to(&s.opens));
        }
        for st in &s.steps {
            let act = st.act.trim();
            if !act.is_empty() {
                let _ = write!(body, " {act}");
            }
            if let Some(l) = &st.line
                && !l.words.trim().is_empty()
            {
                let who = l.who.trim();
                let label = subject(who).unwrap_or_else(|| who.to_string());
                let id = sid(who).unwrap_or_default();
                // The voice, the first time they speak: the reference, or the plan's words.
                let mut voice = String::new();
                if !said_before.iter().any(|w| same(w, who)) {
                    said_before.push(who.to_string());
                    match voice_of(who) {
                        Some(a) => voice = format!(", in the voice of {a},"),
                        None => {
                            let (_, v) = look_of(who);
                            if !v.is_empty() {
                                voice = format!(", in {},", v.trim_end_matches('.'));
                            }
                        }
                    }
                }
                let how = manner(&l.how, &look_of(who).1);
                let _ = write!(
                    body,
                    " {label} {id}{voice} says{}, <d>[English] {}</d>",
                    if how.is_empty() {
                        String::new()
                    } else {
                        format!(" {how}")
                    },
                    end_mark(l.words.trim())
                );
            }
        }
        let _ = writeln!(desc, "{}", body.trim());
    }
    let music = match t.music.trim() {
        m if m.is_empty() || m.eq_ignore_ascii_case("none") => "N/A".to_string(),
        m => m.to_string(),
    };
    let sound = match t.sound.trim() {
        "" => "Quiet room tone throughout.".to_string(),
        s => s.to_string(),
    };
    format!(
        "subject_definitions:\n{}\n\nsummary:\n{}\n\nretention_analysis:\n{}\n\ndetailed_description:\n{}\n\noverall_soundscape:\n{}\n\nnon_diegetic_music:\n{}",
        defs.join("\n"),
        summary,
        if keep.is_empty() {
            "N/A".to_string()
        } else {
            keep.join("\n")
        },
        desc.trim_end(),
        sound,
        music
    )
}

/// The clip's video prompt for a video model with no format of its own: its look, the
/// looks of who's in it, then its shots in order and its sound.
pub fn render_plain(t: &ClipText) -> String {
    let mut out = String::new();
    if !t.style.trim().is_empty() {
        let _ = writeln!(out, "{}", t.style.trim());
    }
    for c in t.cast.iter().filter(|c| !c.look.trim().is_empty()) {
        let _ = writeln!(out, "{} looks like this: {}", c.name.trim(), c.look.trim());
    }
    for (i, s) in t.shots.iter().enumerate() {
        if i > 0 {
            let _ = write!(out, "At {} seconds, cut to: ", secs(s.at));
        }
        out.push_str(s.opens.trim());
        for st in &s.steps {
            let _ = write!(out, " {}", st.act.trim());
            if let Some(l) = &st.line {
                let _ = write!(
                    out,
                    " {} says {}, \"{}\"",
                    l.who.trim(),
                    l.how.trim(),
                    l.words.trim()
                );
            }
        }
        out.push('\n');
    }
    if !t.sound.trim().is_empty() {
        let _ = writeln!(out, "Sound: {}", t.sound.trim());
    }
    out.trim_end().to_string()
}

/// Speech ends on ".", "?" or "!" (the video model's guide).
fn end_mark(words: &str) -> String {
    let w = words.trim().trim_matches('"').trim();
    if w.ends_with(['.', '?', '!']) {
        w.to_string()
    } else {
        format!("{}.", w.trim_end_matches([',', ';', ':']))
    }
}

fn secs(x: f32) -> String {
    let r = (x * 10.0).round() / 10.0;
    if r.fract() == 0.0 {
        format!("{}", r as i64)
    } else {
        format!("{r}")
    }
}

/// The clips along `path`, in order: (beat, its video's seconds).
fn clips<'a>(graph: &'a Graph, path: &[Hop]) -> Vec<(&'a crate::model::Beat, f32)> {
    path.iter()
        .filter_map(|h| graph.beats.get(&h.beat))
        .map(|b| (b, clip_secs(graph, b)))
        .collect()
}

/// A clip's length: its video's (asked for), or what a clip defaults to.
pub fn clip_secs(graph: &Graph, b: &crate::model::Beat) -> f32 {
    match &b.show {
        Show::New { media } | Show::Reuse { media } => graph
            .media
            .get(media)
            .filter(|m| m.kind == MediaKind::Video)
            .and_then(|m| m.made_secs.or(m.seconds))
            .unwrap_or(0.0),
        Show::Keep => 0.0,
    }
}

/// A short label as written, up to the first line break or stray JSON (Gemma once ran
/// on into "}] {_} (_Note: ..." inside one).
pub fn label(s: &str) -> String {
    s.split(['\n', '{', '}', '[', ']'])
        .next()
        .unwrap_or_default()
        .trim()
        .to_string()
}

/// An mp4's length (seconds), from its movie header; `None` when it isn't one.
pub fn mp4_secs(bytes: &[u8]) -> Option<f32> {
    let be32 = |b: &[u8], at: usize| -> Option<u64> {
        Some(u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?) as u64)
    };
    let be64 = |b: &[u8], at: usize| -> Option<u64> {
        Some(u64::from_be_bytes(b.get(at..at + 8)?.try_into().ok()?))
    };
    // The boxes in `b`: (type, body).
    let boxes = |b: &'_ [u8]| {
        let mut out: Vec<([u8; 4], std::ops::Range<usize>)> = vec![];
        let mut at = 0usize;
        while at + 8 <= b.len() {
            let Some(size) = be32(b, at) else { break };
            let kind: [u8; 4] = b[at + 4..at + 8].try_into().ok().unwrap_or_default();
            let (head, size) = match size {
                1 => (16, be64(b, at + 8).unwrap_or(0) as usize),
                0 => (8, b.len() - at),
                n => (8, n as usize),
            };
            if size < head || at + size > b.len() {
                break;
            }
            out.push((kind, at + head..at + size));
            at += size;
        }
        out
    };
    let moov = boxes(bytes).into_iter().find(|(k, _)| k == b"moov")?.1;
    let moov = &bytes[moov];
    let mvhd = boxes(moov).into_iter().find(|(k, _)| k == b"mvhd")?.1;
    let h = &moov[mvhd];
    let (scale, dur) = if h.first() == Some(&1) {
        (be32(h, 20)?, be64(h, 24)?)
    } else {
        (be32(h, 12)?, be32(h, 16)?)
    };
    (scale > 0).then(|| dur as f32 / scale as f32)
}

/// An mp4 with its index (moov) moved in front of its media data (mdat), chunk offsets
/// shifted to match: a player can start it from its first bytes instead of fetching its
/// end first (thinfer writes the index last). `None`: already so, or not an mp4 this
/// understands (kept as it is).
pub fn faststart(bytes: &[u8]) -> Option<Vec<u8>> {
    // Top-level boxes: (type, whole box range).
    /// A box: its type, where it is, and its header's length.
    type Boxed = ([u8; 4], std::ops::Range<usize>, usize);
    fn boxes(b: &[u8]) -> Option<Vec<Boxed>> {
        let mut out = vec![];
        let mut at = 0usize;
        while at + 8 <= b.len() {
            let size = u32::from_be_bytes(b[at..at + 4].try_into().ok()?) as u64;
            let kind: [u8; 4] = b[at + 4..at + 8].try_into().ok()?;
            let (head, size) = match size {
                1 => (
                    16usize,
                    u64::from_be_bytes(b.get(at + 8..at + 16)?.try_into().ok()?),
                ),
                0 => (8, (b.len() - at) as u64),
                n => (8, n),
            };
            let end = at.checked_add(usize::try_from(size).ok()?)?;
            if size < head as u64 || end > b.len() {
                return None;
            }
            out.push((kind, at..end, head));
            at = end;
        }
        (at == b.len()).then_some(out)
    }
    // Every chunk offset table under `b` (a box body), shifted by `by`.
    fn shift(b: &mut [u8], by: u64) -> Option<()> {
        for (kind, r, head) in boxes(b)? {
            let body = r.start + head..r.end;
            match &kind {
                b"trak" | b"mdia" | b"minf" | b"stbl" => shift(&mut b[body], by)?,
                b"stco" => {
                    let t = &mut b[body];
                    let n = u32::from_be_bytes(t.get(4..8)?.try_into().ok()?) as usize;
                    for i in 0..n {
                        let e = t.get_mut(8 + 4 * i..12 + 4 * i)?;
                        let v = u32::from_be_bytes((&*e).try_into().ok()?) as u64 + by;
                        e.copy_from_slice(&u32::try_from(v).ok()?.to_be_bytes());
                    }
                }
                b"co64" => {
                    let t = &mut b[body];
                    let n = u32::from_be_bytes(t.get(4..8)?.try_into().ok()?) as usize;
                    for i in 0..n {
                        let e = t.get_mut(8 + 8 * i..16 + 8 * i)?;
                        let v = u64::from_be_bytes((&*e).try_into().ok()?) + by;
                        e.copy_from_slice(&v.to_be_bytes());
                    }
                }
                _ => {}
            }
        }
        Some(())
    }
    let top = boxes(bytes)?;
    let moov = top.iter().position(|(k, _, _)| k == b"moov")?;
    let mdat = top.iter().position(|(k, _, _)| k == b"mdat")?;
    if moov < mdat {
        return None;
    }
    let (_, mr, mh) = &top[moov];
    let mut index = bytes[mr.clone()].to_vec();
    shift(&mut index[*mh..], mr.len() as u64)?;
    let mut out = Vec::with_capacity(bytes.len());
    for (i, (_, r, _)) in top.iter().enumerate() {
        if i == mdat {
            out.extend_from_slice(&index);
        }
        if i != moov {
            out.extend_from_slice(&bytes[r.clone()]);
        }
    }
    Some(out)
}

/// The film's length up to and including `path` (seconds).
pub fn length(graph: &Graph, path: &[Hop]) -> f32 {
    clips(graph, path).iter().map(|(_, s)| s).sum()
}

/// Clips in the take the last of `path` belongs to (0: no clips yet).
pub fn take_len(graph: &Graph, path: &[Hop]) -> usize {
    let mut n = 0;
    for (b, _) in clips(graph, path).iter().rev() {
        n += 1;
        if b.clip.as_ref().is_none_or(|c| c.join == Join::Cut) {
            break;
        }
    }
    n
}

fn mmss(secs: f32) -> String {
    let s = secs.max(0.0).round() as u32;
    format!("{}:{:02}", s / 60, s % 60)
}

/// What the clip after `parent` may do. `model_secs`: the video models' own longest clip.
pub fn allow(graph: &Graph, parent: &[Hop], model_secs: Option<f32>) -> Allow {
    let res = Resolver::new(graph, parent, None);
    let settings = res.settings();
    let mut max_secs = settings.movie.clip_secs.max(CLIP_MIN);
    if let Some(m) = model_secs.filter(|m| *m >= CLIP_MIN) {
        max_secs = max_secs.min(m);
    }
    // Only a clip with a video carries on (not a story's screen left from before the
    // kind was switched, nor a clip whose video failed).
    let prev_ok = parent
        .last()
        .and_then(|h| graph.beats.get(&h.beat))
        .filter(|b| b.clip.is_some())
        .and_then(|b| match &b.show {
            Show::New { media } => graph.media.get(media),
            _ => None,
        })
        .is_some_and(|m| {
            m.kind == MediaKind::Video && m.status != crate::model::MediaStatus::Failed
        });
    Allow {
        cont: prev_ok && (take_len(graph, parent) as u32) < takes(&settings),
        max_secs,
    }
}

/// The longest take, in clips.
fn takes(settings: &crate::model::Settings) -> u32 {
    if settings.movie.one_take {
        u32::MAX
    } else {
        settings.movie.take_clips.max(1)
    }
}

/// The plan the clip after `parent` is written from: (the clip it starts at, the plan),
/// while it has a clip there. `target`: a clip being written again (its own plan counts).
pub fn plan_for(graph: &Graph, parent: &[Hop], target: Option<&str>) -> Option<(usize, FilmPlan)> {
    let at = parent.len();
    let own = target
        .and_then(|t| graph.beats.get(t))
        .and_then(|b| b.clip.as_ref()?.plan.clone())
        .map(|p| (at, *p));
    let (start, plan) = own.or_else(|| {
        parent.iter().enumerate().rev().find_map(|(i, h)| {
            let p = graph.beats.get(&h.beat)?.clip.as_ref()?.plan.clone()?;
            Some((i, *p))
        })
    })?;
    (at >= start && at - start < plan.clips().len()).then_some((start, plan))
}

/// What a plan made after `parent` keeps to (the rest of the film, from there).
pub fn plan_allow(graph: &Graph, parent: &[Hop], allow: &Allow) -> PlanAllow {
    let settings = Resolver::new(graph, parent, None).settings();
    let made = length(graph, parent);
    let (shortest, longest) = settings.movie_secs();
    PlanAllow {
        shortest: (shortest - made).max(CLIP_MIN),
        longest: (longest - made).max(CLIP_MIN),
        max_secs: allow.max_secs,
        take_clips: takes(&settings),
        one_take: settings.movie.one_take,
        first_cont: allow.cont,
        paced: settings.movie.plan_paced,
    }
}

/// What a clip's turn keeps to: clip `idx` of `plan`.
pub fn clip_allow(
    graph: &Graph,
    parent: &[Hop],
    plan: &FilmPlan,
    idx: usize,
    allow: &Allow,
) -> ClipAllow {
    let settings = Resolver::new(graph, parent, None).settings();
    let seconds = plan
        .clips()
        .get(idx)
        .map_or(allow.max_secs, |(_, c)| c.seconds)
        .clamp(CLIP_MIN, allow.max_secs);
    ClipAllow {
        seconds,
        shots: settings.movie.clip_shots.max(1),
        names: plan
            .cast
            .iter()
            .map(|c| c.name.trim().to_string())
            .filter(|n| !n.is_empty())
            .collect(),
        lines: plan
            .clips()
            .get(idx)
            .map(|(_, c)| c.lines.clone())
            .unwrap_or_default(),
    }
}

/// The clip as kept: what the turn wrote, with what its prompt takes from the plan.
pub fn clip_text(plan: &FilmPlan, idx: usize, out: &ClipOut, seconds: f32) -> ClipText {
    let clips = plan.clips();
    let (scene, planned) = clips
        .get(idx)
        .map(|(s, c)| (*s, (*c).clone()))
        .unwrap_or_default();
    let mut t = ClipText {
        style: plan.style.trim().to_string(),
        summary: planned.action.trim().to_string(),
        shots: out.shots.clone(),
        sound: out.sound.trim().to_string(),
        music: plan
            .scenes
            .get(scene)
            .map(|s| s.music.trim().to_string())
            .unwrap_or_default(),
        ends: out.ends.trim().to_string(),
        cast: vec![],
        seconds,
        opens_on: String::new(),
    };
    t.cast = t
        .in_view()
        .iter()
        .map(|n| PlanCast {
            name: n.clone(),
            look: plan.look_at(n, scene),
            voice: plan
                .cast_of(n)
                .map(|c| c.voice.trim().to_string())
                .unwrap_or_default(),
        })
        .collect();
    t
}

/// The film-wide part of both turns: its lengths and the author's setup.
fn film_context(graph: &Graph, parent: &[Hop], target: Option<&str>, max_secs: f32) -> String {
    let res = Resolver::new(graph, parent, target);
    let settings = res.settings();
    let mut sys = String::new();
    let (shortest, longest) = settings.movie_secs();
    let _ = write!(
        sys,
        "\n\n# This film\nIt runs {} to {}. Each clip runs {}-{} seconds, most of them {} to {}.",
        mmss(shortest),
        mmss(longest),
        CLIP_MIN,
        secs(max_secs),
        (max_secs * 0.6).round().max(CLIP_MIN),
        secs(max_secs),
    );
    let n = settings.movie.clip_shots.max(1);
    let shots = format!(
        "A clip holds at most {n} shot{}.",
        if n == 1 {
            " (no cuts inside a clip)"
        } else {
            "s"
        }
    );
    if settings.movie.one_take {
        let _ = writeln!(
            sys,
            " The whole film is one unbroken chain: every clip after the first continues from the last frame of the one before. {shots}"
        );
    } else {
        let t = settings.movie.take_clips.max(1);
        let _ = writeln!(
            sys,
            " {} {shots}",
            if t == 1 {
                "Every clip is a cut (no clip continues another).".to_string()
            } else {
                format!("At most {t} clips in one unbroken take: then it must cut.")
            },
        );
    }
    let prompts = res.prompts();
    for p in prompts.iter().filter(|p| p.id == STORY_PROMPT) {
        let _ = writeln!(sys, "\n## The film (from the author)\n{}", p.text.trim());
    }
    for p in prompts.iter().filter(|p| p.id == STYLE_PROMPT) {
        let _ = writeln!(
            sys,
            "\n## Visual style (from the author)\n{}",
            p.text.trim()
        );
    }
    for p in prompts.iter().filter(|p| {
        p.id != STORY_PROMPT
            && p.id != STYLE_PROMPT
            && p.id != PICTURE_PROMPT
            && p.id != MEDIA_PROMPT
            && p.scope == Scope::FromHere
    }) {
        let _ = writeln!(
            sys,
            "\n## {} (from the author: it overrides the above where they differ)\n{}",
            if p.id == STEER_PROMPT {
                "Latest direction"
            } else {
                "Direction"
            },
            p.text.trim()
        );
    }
    let objects = res.objects();
    if !objects.is_empty() {
        sys.push_str("\n## Cast and places (from the author; use these names)\n");
        for o in &objects {
            let _ = write!(sys, "- {}: {}", o.name, o.description.trim());
            if let Some(r) = o.refs.iter().find(|r| {
                graph
                    .media
                    .get(&r.media)
                    .is_some_and(|m| m.kind == MediaKind::Image)
            }) {
                let gives = if r.use_for.trim().is_empty() {
                    "all it shows".to_string()
                } else {
                    r.use_for.trim().to_string()
                };
                let _ = write!(
                    sys,
                    " [reference picture: {}. It gives {gives}: the look leaves that out, not even a color]",
                    r.caption.trim().trim_end_matches('.')
                );
            }
            if o.talks && settings.story.voices {
                match o.voice.as_ref().map(|v| v.description.trim()) {
                    Some(d) if !d.is_empty() => {
                        let _ = write!(sys, " [voice: {d}]");
                    }
                    Some(_) => sys.push_str(" [has a voice]"),
                    None => {}
                }
            }
            sys.push('\n');
        }
    }
    sys
}

/// What each reference picture gives, said as a rule for the looks.
fn ref_rules(graph: &Graph, parent: &[Hop], target: Option<&str>) -> String {
    let res = Resolver::new(graph, parent, target);
    let refs: Vec<String> = res
        .objects()
        .iter()
        .filter_map(|o| {
            let r = o.refs.iter().find(|r| {
                graph
                    .media
                    .get(&r.media)
                    .is_some_and(|m| m.kind == MediaKind::Image)
            })?;
            // (2026-12-03: told only "say nothing about what it shows", Gemma gave a man
            // whose picture shows his clothes a jersey of another color, and the video
            // followed the words.)
            let gives = if r.use_for.trim().is_empty() {
                format!("all that \"{}\" shows", r.caption.trim())
            } else {
                r.use_for.trim().to_string()
            };
            Some(format!(
                "- {}: {}. The picture gives {gives}: {}'s look says nothing about that, not even a color; only the rest.",
                o.name,
                r.caption.trim(),
                o.name
            ))
        })
        .collect();
    if refs.is_empty() {
        return String::new();
    }
    format!(
        "Reference pictures (what each gives is never written in a look, not even a color: your words would override the picture):\n{}\n",
        refs.join("\n")
    )
}

/// What a second of film holds of talk over a whole film (words): there are pauses, looks
/// and stretches with none.
const TALK_PER_SEC: f32 = 1.3;

/// A script's words for each second of film, directions and all (left open, one ran to
/// 2300 words for two and a half minutes).
const SCRIPT_PER_SEC: f32 = 4.0;

/// What it settles before the script's first word (at the ask: 2026-12-22, three films of
/// three got past the stock version and a real turn this way).
const SCRIPT_ASK: &str = "Before the script, in at most five short lines: \"Not this:\", the version of this film everyone would write (its middle, its ending, its best-known joke or line); \"Instead:\", what happens in yours that only these people would do; \"Turn:\", the moment it can't go back, and what someone gives up or does there; \"Last image:\", and the earlier moment that sets it up. Then a line with only \"SCRIPT\", and after it the script itself.\n";

/// The script's turn: the whole film's story, or (after `parent`'s clips) the rest of it.
pub fn script_chat(graph: &Graph, parent: &[Hop], target: Option<&str>, allow: &PlanAllow) -> Chat {
    let system = format!(
        "{SCRIPT_PROMPT}{}",
        film_context(graph, parent, target, allow.max_secs)
    );
    let mut u = so_far(graph, parent);
    let (lo, hi) = (allow.shortest.round(), allow.longest.round());
    let _ = writeln!(
        u,
        "# NOW\nWrite the script of {}. It plays in {lo} to {hi} seconds: room for about {} spoken words in all, at most, and about {} separate things happening. The whole script is at most {} words, stage directions included: enough happens to fill the film, and every second counts. Everything the author asks for in it happens on screen, in their order.",
        if parent.is_empty() {
            "the whole film"
        } else {
            "the rest of the film, from where it stands now"
        },
        (hi * TALK_PER_SEC).round(),
        (hi / 4.0).round().max(1.0),
        (hi * SCRIPT_PER_SEC).round(),
    );
    directions(&mut u, graph, parent, target);
    u.push_str(SCRIPT_ASK);
    Chat {
        sys: hash_text(&system),
        system,
        history: vec![],
        user: u,
    }
}

/// The script's second turn: its own hard editor, then written again. (A first draft sets
/// things up and just stops; 2026-12-22, two of two got a climax and an ending this way, in
/// half the time of one draft with reasoning.)
pub fn edit_chat(first: &Chat, draft: &str, allow: &PlanAllow) -> Chat {
    let mut history = first.history.clone();
    history.push((String::new(), first.user.clone(), draft.to_string()));
    Chat {
        system: first.system.clone(),
        sys: first.sys,
        history,
        user: format!(
            "Read your draft as a hard editor who has seen a thousand of these. First, one short line for each thing the author asked for (every event, person, place, rule and the ending they gave), in their own words, with who does it: then what the draft has them do there, and \"as asked\", \"not as asked\" (someone else does it, or alone, or it goes another way) or \"missing\". Then, in at most six short lines, name what is weakest: Does what is at stake come to a head on screen, and does someone do something about it that costs them or changes things (or does it only stop)? Is the ending set up by something we saw earlier, and does it surprise? Which moments are stock, or could be cut without loss? Which lines explain, or could be said by anyone? What was planted and never used? Then a line with only \"SCRIPT\", and after it the whole script again, better, in the same form, at most {} words: keep what is good word for word, replace what isn't, put in everything that was missing, make everything that isn't as asked happen just as the author has it (what they asked for stands above your own ideas, their ending most of all), and make room for a real climax and ending.\n",
            (allow.longest * SCRIPT_PER_SEC).round(),
        ),
    }
}

/// How far a plan falls short of the least the author wants (seconds), if it does.
pub fn short_of(plan: &FilmPlan, allow: &PlanAllow) -> Option<f32> {
    let short = allow.shortest - plan.secs();
    // (Lengths are told and shown in whole seconds.)
    (short.round() > 0.0).then_some(short)
}

/// A script that turned out too short once laid out: written again with more story, told how
/// long it really runs.
pub fn longer_chat(first: &Chat, script: &str, secs: f32, allow: &PlanAllow) -> Chat {
    let mut history = first.history.clone();
    history.push((String::new(), first.user.clone(), script.to_string()));
    Chat {
        system: first.system.clone(),
        sys: first.sys,
        history,
        user: format!(
            "Laid out in clips, that script runs {}, and the film is {} to {} long. It needs more story, not slower or longer versions of the same: something else goes wrong, is found out, tried or paid for, on the way to the same ending. Write a line with only \"SCRIPT\", and after it the whole script again with that in it, in the same form; keep what is good word for word.\n",
            mmss(secs),
            mmss(allow.shortest),
            mmss(allow.longest)
        ),
    }
}

/// A script as kept (`Err`: nothing to go on): after its editor's
/// notes, when it has them.
pub fn parse_script(reply: &str) -> Result<String, String> {
    let t = reply.trim().trim_matches('`').trim();
    let mut at = 0;
    let mut from = 0;
    for l in t.split_inclusive('\n') {
        at += l.len();
        if l.trim_matches(|c: char| !c.is_alphanumeric())
            .eq_ignore_ascii_case("script")
        {
            from = at;
            break;
        }
    }
    let t = t[from..].trim();
    if words(t) < 40 {
        return Err("it has no script: write it out, scene by scene, with every line".into());
    }
    Ok(one_row_lines(t))
}

/// The clips made so far, for planning the rest of a film.
fn so_far(graph: &Graph, parent: &[Hop]) -> String {
    let mut u = String::new();
    let done = clips(graph, parent);
    if !done.is_empty() {
        u.push_str("# THE FILM SO FAR\n");
        let mut at = 0.0;
        for (i, (b, s)) in done.iter().enumerate() {
            let _ = writeln!(
                u,
                "Clip {} at {} [{}, {} s]: {}",
                i + 1,
                mmss(at),
                match b.clip.as_ref().map(|c| c.join) {
                    Some(Join::Continue) => "continue",
                    _ => "cut",
                },
                secs(*s),
                b.lines.first().map(|l| l.text.as_str()).unwrap_or("")
            );
            at += s;
        }
        if let Some(t) = done
            .last()
            .and_then(|(b, _)| b.clip.as_ref()?.text.as_ref())
        {
            let _ = writeln!(u, "The last clip ends on: {}", t.ends.trim());
            for c in &t.cast {
                let _ = writeln!(u, "{} looks now: {}", c.name, c.look.trim());
            }
        }
        u.push('\n');
    }
    u
}

/// The author's directions for this turn.
fn directions(u: &mut String, graph: &Graph, parent: &[Hop], target: Option<&str>) {
    if let Some(p) = target.and_then(|t| here_direction(graph, t)) {
        let _ = writeln!(u, "Direction (from the author): {p}");
    }
    if let Some(p) = next_direction(graph, parent) {
        let _ = writeln!(u, "Direction (from the author): {p}");
    }
}

/// The plan's turn: the whole film, or (after `parent`'s clips) the rest of it, laid out
/// from its `script` when it has one.
pub fn plan_chat(
    graph: &Graph,
    parent: &[Hop],
    target: Option<&str>,
    allow: &PlanAllow,
    script: &str,
) -> Chat {
    let lines = spoken(script).len();
    let system = format!(
        "{}{}",
        with_notes(PLAN_PROMPT)
            .replace(
                "{PACE}",
                if allow.paced {
                    "; \"secs\", how long it takes on screen (a line takes at least its words at two to three a second). A clip runs as long as its moments add up to"
                } else {
                    ""
                }
            )
            .replace(
                "{LINE}",
                if lines > 0 {
                    "the number of the script's line said in it, or 0 when no one speaks"
                } else {
                    "\"who\" and the exact \"words\", or null when no one speaks in it"
                }
            )
            .replace(
                "{SECONDS}",
                if allow.paced { "" } else { "\"seconds\"; " }
            ),
        film_context(graph, parent, target, allow.max_secs)
    );
    let sys = hash_text(&system);
    let done = clips(graph, parent);
    let mut u = so_far(graph, parent);
    if !script.trim().is_empty() {
        let _ = writeln!(u, "# YOUR SCRIPT\n{}\n", numbered(script).trim_end());
    }
    let made = length(graph, parent);
    let _ = writeln!(
        u,
        "# NOW\nPlan {}. Its clips add up to between {} and {} seconds.",
        if done.is_empty() {
            "the whole film".to_string()
        } else {
            format!(
                "the rest of the film, from clip {} at {}",
                done.len() + 1,
                mmss(made)
            )
        },
        allow.shortest.round(),
        allow.longest.round()
    );
    if !done.is_empty() {
        u.push_str(if allow.first_cont {
            "Its first clip may continue the last clip, or cut.\n"
        } else {
            "Its first clip is a cut.\n"
        });
    }
    u.push_str(&ref_rules(graph, parent, target));
    directions(&mut u, graph, parent, target);
    if !script.trim().is_empty() {
        u.push_str("Lay out your script: every scene, every thing that happens and every spoken line of it, in its order, given to clips and moments. Add what the camera needs (who is where, looks, reactions, what the camera does), never another story. Where it runs too long or too short, trim or let moments breathe. Moments are as uneven as life: a glance or a retort takes 1 or 2 seconds, a look that matters or a thing being done 5 to 8; never one length after another. \"music\" is only the score: no sounds of the place.\n");
    }
    u.push_str("Write the plan: the story first, then its look, its cast, and every scene with every clip in order, so the film ends with its last clip.\n");
    if lines > 0 {
        let _ = writeln!(
            u,
            "The script's {lines} spoken lines are numbered [1] to [{lines}]. Each of them is said in a moment of its own: that moment's \"line\" is its number, and its \"do\" is how they look or what they do while saying it."
        );
    }
    Chat {
        system,
        sys,
        history: vec![],
        user: u,
    }
}

/// A clip's turn: the system prompt (film-wide, with the plan), and the user turn.
pub fn chat(
    graph: &Graph,
    parent: &[Hop],
    target: Option<&str>,
    segment: usize,
    (start, plan): (usize, &FilmPlan),
    allow: &Allow,
) -> Chat {
    let system = format!(
        "{}{}\n# YOUR PLAN\n{}",
        with_notes(CLIP_PROMPT),
        film_context(graph, parent, target, allow.max_secs),
        plan_text(plan, start)
    );
    let sys = hash_text(&system);
    let mut history = Vec::new();
    let mut complete = false;
    for h in parent.iter().rev() {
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
        if b.seg_start {
            complete = true;
            break;
        }
    }
    history.reverse();
    if !complete || history.len() >= segment {
        history.clear();
    }
    let user = clip_turn(graph, parent, target, (start, plan), allow);
    Chat {
        system,
        sys,
        history,
        user,
    }
}

fn clip_turn(
    graph: &Graph,
    parent: &[Hop],
    target: Option<&str>,
    (start, plan): (usize, &FilmPlan),
    allow: &Allow,
) -> String {
    let mut u = String::new();
    let idx = parent.len().saturating_sub(start);
    let all = plan.clips();
    let n = parent.len() + 1;
    let Some((si, c)) = all.get(idx).copied() else {
        return u;
    };
    let scene = &plan.scenes[si];
    let seconds = c.seconds.clamp(CLIP_MIN, allow.max_secs);
    // The clip before, as written (its last moment is where this one may start).
    if let Some(t) = parent
        .last()
        .and_then(|h| graph.beats.get(&h.beat))
        .and_then(|b| b.clip.as_ref()?.text.as_ref())
    {
        let _ = writeln!(
            u,
            "# THE CLIP BEFORE (clip {}, as you wrote it)\n{}\n",
            n - 1,
            t.plain()
        );
    }
    let _ = writeln!(
        u,
        "# CLIP {n} of {}\nAt {}, {} seconds, in the scene \"{}\".",
        start + all.len(),
        mmss(length(graph, parent)),
        secs(seconds),
        scene.title.trim()
    );
    let opens_scene = idx == 0 || all.get(idx - 1).is_some_and(|(s, _)| *s != si);
    if opens_scene {
        let _ = writeln!(
            u,
            "It opens the scene. Place: {}\nBlocking: {}",
            scene.place.trim(),
            scene.blocking.trim()
        );
    } else {
        let _ = writeln!(u, "Place: {}", scene.place.trim());
    }
    u.push_str(match (parent.is_empty(), c.join, allow.cont) {
        (true, _, _) => "It's the film's opening: a cut.\n",
        (false, Join::Continue, true) => {
            "It continues the clip before: it starts on that clip's last frame (where it \"ends on\", above) and carries that moment straight on. Its first shot's \"opens\" is that frame as it ended: the same framing, the same positions, nothing added (the video model paints all that \"opens\" names into its first frame); anything new comes in only as the camera moves to it or it enters. If its first planned moment starts with a cut, the first shot still opens on that frame and holds it a beat (a reaction, a breath), and the cut comes after.\n"
        }
        (false, Join::Continue, false) => {
            "It was planned to continue, but must cut (the clip before can't be carried on): open on a fresh shot of the same moment.\n"
        }
        (false, Join::Cut, _) => "It's a cut.\n",
    });
    if c.moments.is_empty() {
        let _ = writeln!(u, "Planned: {}", c.action.trim());
        for l in &c.lines {
            let _ = writeln!(u, "- {}: \"{}\"", l.who.trim(), l.words.trim());
        }
    } else {
        u.push_str("Planned, moment by moment (keep every moment, in this order, at about its length; every line word for word; a cut may fall between moments):
");
        for m in &c.moments {
            let _ = writeln!(u, "- {}", moment_line(m));
        }
    }
    if !c.in_view.is_empty() {
        u.push_str("Looks in this clip (they go to the video model as written here):\n");
        for name in &c.in_view {
            let _ = writeln!(u, "- {}: {}", name.trim(), plan.look_at(name, si));
        }
    }
    match all.get(idx + 1) {
        Some((_, next)) => {
            let _ = writeln!(
                u,
                "The clip after ({}): {}",
                match next.join {
                    Join::Continue => "continues from this one's last frame",
                    Join::Cut => "a cut",
                },
                next.action.trim()
            );
        }
        None => u.push_str("This is the film's last clip: it ends the film.\n"),
    }
    u.push_str(&ref_rules(graph, parent, target));
    if let Some(t) = target {
        u.push_str("Write a fresh take on this clip (the previous take was rejected).\n");
        if let Some(p) = here_direction(graph, t) {
            let _ = writeln!(u, "Direction for this clip: {p}");
        }
    }
    if let Some(p) = next_direction(graph, parent) {
        let _ = writeln!(u, "Direction for this clip (from the author): {p}");
    }
    let _ = writeln!(
        u,
        "Write clip {n} out in full: its shots (the first at 0), each with who's in view, how it opens and every step, moment by moment, with every line; its sound; how it ends. Its shots run to at least {} words in all.\n\
- Only the planned lines are lines: breaths, laughs, animal and other noises are written in \"do\".\n\
- \"how\" is how this line is said at this moment, and what the speaker is after with it; never what their voice is like in general.\n\
- A new shot is a clearly different picture: another size, angle or subject. If the framing would be the same, stay in the shot.\n\
- \"sound\" is only what could be heard in the place itself; the film's music is added separately, so don't mention it.",
        (AIM_PER_SEC * c.seconds).round()
    );
    u
}

/// One clip of the film, for the player and the map.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FilmClip {
    pub beat: crate::model::BeatId,
    /// Its video (`None`: none asked for).
    pub media: Option<crate::model::MediaId>,
    pub seconds: f32,
    /// Where it starts in the film (seconds).
    pub start: f32,
    pub join: Join,
    /// It opens a scene: the scene's title.
    pub label: Option<String>,
    /// What happens in it.
    pub what: String,
    pub status: crate::model::MediaStatus,
    /// Its video's take (a new one plays in place of the old).
    pub tries: u32,
    /// Being made again (the take shown stays until the new one's made).
    pub redoing: bool,
    /// How long it took: its writing, and its video (`screen`).
    #[serde(default, skip_serializing_if = "crate::view::Took::is_empty")]
    pub took: crate::view::Took,
    /// Being written again or filmed right now: how far along.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub making: Option<Making>,
}

/// Work under way on a clip.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Making {
    /// "writing" (its prompt and particulars), "filming", or "waiting" (its turn in the
    /// line, or a model loading).
    pub stage: String,
    /// How far (0..1), when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<f32>,
    /// How long it's been at it (seconds).
    pub secs: f32,
}

/// The film as it stands: every clip written so far along the way the player is on.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FilmView {
    pub clips: Vec<FilmClip>,
    pub planned_secs: f32,
    /// The least the author wants it to run (seconds), when it's planned shorter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub short_of: Option<f32>,
    /// Seconds from the start that can be watched straight through (made, in order).
    pub made_secs: f32,
    /// It has its last clip.
    pub ended: bool,
    /// Who and what in the setup still needs a reference picture: nothing is written
    /// until each has one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unpictured: Vec<String>,
    /// The clip after the last one written, while it's being written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<Making>,
}

/// The film's clips: the way `path` went (from the opening), then on down the newest
/// version of each clip after it.
pub fn film_line(graph: &Graph, path: &[Hop]) -> Vec<crate::model::BeatId> {
    let mut out: Vec<crate::model::BeatId> = path.iter().map(|h| h.beat.clone()).collect();
    if out.is_empty() {
        out.extend(graph.root.clone());
    }
    while let Some(last) = out.last() {
        let Some(next) = graph.follow(last, 0, None) else {
            break;
        };
        if out.contains(&next.id) || out.len() > 10_000 {
            break;
        }
        out.push(next.id.clone());
    }
    out.retain(|b| graph.beats.contains_key(b));
    out
}

/// Who and what in a movie's setup (along `path`) has no reference picture. A voice
/// goes to the video model only with a picture, so a movie needs one of each.
pub fn unpictured(graph: &Graph, path: &[Hop]) -> Vec<String> {
    if !is_movie(graph) {
        return vec![];
    }
    let res = Resolver::new(graph, path, None);
    res.objects()
        .iter()
        .filter(|o| o.refs.is_empty())
        .map(|o| o.name.clone())
        .collect()
}

/// Whether the project is a movie.
pub fn is_movie(graph: &Graph) -> bool {
    graph.kind() == crate::model::Kind::Movie
}

pub fn film_view(graph: &Graph, path: &[Hop]) -> FilmView {
    use crate::model::MediaStatus;
    let res = Resolver::new(graph, path, None);
    let mut clips = vec![];
    let mut start = 0.0;
    let mut made = 0.0;
    let mut gap = false;
    let mut ended = false;
    // The film's length as planned: where its (last) plan starts, and the plan's clips.
    let mut planned: Option<f32> = None;
    for id in film_line(graph, path) {
        let b = &graph.beats[&id];
        if let Some(p) = b.clip.as_ref().and_then(|c| c.plan.as_ref()) {
            planned = Some(start + p.secs());
        }
        let media = match &b.show {
            Show::New { media } | Show::Reuse { media } => graph.media.get(media),
            Show::Keep => None,
        };
        let seconds = clip_secs(graph, b);
        let status = media.map_or(MediaStatus::Failed, |m| m.status);
        if status == MediaStatus::Ready && !gap {
            made += seconds;
        } else {
            gap = true;
        }
        ended |= b.next == crate::model::Next::End;
        clips.push(FilmClip {
            beat: id.clone(),
            media: media.map(|m| m.id.clone()),
            seconds,
            start,
            join: b.clip.as_ref().map_or(Join::Cut, |c| c.join),
            label: b.label.clone(),
            what: b.lines.first().map(|l| l.text.clone()).unwrap_or_default(),
            status,
            tries: media.map_or(0, |m| m.made.tries),
            redoing: media.is_some_and(|m| m.made.redo.is_some()),
            took: crate::view::Took::of(graph, b),
            making: None,
        });
        start += seconds;
    }
    FilmView {
        clips,
        planned_secs: planned.unwrap_or_else(|| res.settings().movie_secs().1),
        short_of: planned
            .map(|p| (p, res.settings().movie_secs().0))
            .filter(|(p, least)| (least - p).round() > 0.0)
            .map(|(_, least)| least),
        made_secs: made,
        ended,
        unpictured: unpictured(graph, &[]),
        next: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan(clips: Vec<(f32, Join)>) -> FilmPlan {
        FilmPlan {
            story: "s".into(),
            style: "watercolor".into(),
            cast: vec![
                PlanCast {
                    name: "Ruth".into(),
                    look: "a yellow oilskin".into(),
                    voice: "a dry, low voice".into(),
                },
                PlanCast {
                    name: "Ilse Brandt".into(),
                    look: "a navy peacoat".into(),
                    voice: String::new(),
                },
            ],
            scenes: vec![PlanScene {
                title: "Dock".into(),
                place: "a dock".into(),
                blocking: "Ruth left, Ilse right".into(),
                music: "none".into(),
                changes: vec![],
                clips: clips
                    .into_iter()
                    .map(|(seconds, join)| PlanClip {
                        seconds,
                        join,
                        in_view: vec!["Ruth".into()],
                        action: "Ruth waits.".into(),
                        lines: vec![PlanLine {
                            who: "Ruth".into(),
                            words: "go".into(),
                        }],
                        moments: vec![],
                    })
                    .collect(),
            }],
            script: String::new(),
        }
    }

    fn pa(take_clips: u32) -> PlanAllow {
        PlanAllow {
            shortest: 20.0,
            longest: 40.0,
            max_secs: 10.0,
            take_clips,
            one_take: false,
            first_cont: false,
            paced: false,
        }
    }

    #[test]
    fn a_plan_keeps_to_the_films_length_and_takes() {
        use Join::*;
        let ok = plan(vec![(10.0, Cut), (10.0, Continue), (10.0, Cut)]);
        assert_eq!(check_plan(&ok, &pa(2)), None);
        // Short of the film: it ends too soon.
        let short = plan(vec![(5.0, Cut), (5.0, Cut)]);
        assert!(short_of(&short, &pa(2)).is_some());
        // A take longer than allowed, and a first clip that continues.
        let long = plan(vec![(10.0, Continue), (10.0, Continue), (10.0, Continue)]);
        assert_eq!(
            check_plan(&long, &pa(2)).unwrap().kinds,
            vec!["take", "first_cut"]
        );
        // Neither sends the plan back: it cuts there.
        let mut settled = long.clone();
        settle_plan(&mut settled, &pa(2));
        assert_eq!(
            settled,
            plan(vec![(10.0, Cut), (10.0, Continue), (10.0, Cut)])
        );
        // One unbroken shot: every clip after the first continues.
        let mut one = pa(u32::MAX);
        one.one_take = true;
        assert_eq!(check_plan(&ok, &one).unwrap().kinds, vec!["one_take"]);
        let all = plan(vec![(10.0, Cut), (10.0, Continue), (10.0, Continue)]);
        assert_eq!(check_plan(&all, &one), None);
        // There the settings decide every join: the plan isn't asked for them.
        assert!(
            plan_schema(&one, 0)["properties"]["scenes"]["items"]["properties"]["clips"]["items"]
                ["properties"]
                .get("join")
                .is_none()
        );
        let mut cuts = plan(vec![(10.0, Cut), (10.0, Cut), (10.0, Cut)]);
        settle_joins(&mut cuts, &one);
        assert_eq!(cuts, all);
        let mut kept = ok.clone();
        settle_joins(&mut kept, &pa(2));
        assert_eq!(kept, ok);
        // Someone not in the cast; more words than the clip holds.
        let mut odd = ok.clone();
        odd.scenes[0].clips[0].in_view.push("Tomasz".into());
        odd.scenes[0].clips[1].lines[0].words = "word ".repeat(40);
        let f = check_plan(&odd, &pa(2)).unwrap();
        assert_eq!(f.kinds, vec!["speech"]);
        assert_eq!(uncast(&odd), vec!["Tomasz"]);
        // A first name stands for the whole one.
        let mut first = ok.clone();
        first.scenes[0].clips[0].in_view.push("Ilse".into());
        assert_eq!(check_plan(&first, &pa(2)), None);
        // With takes of one clip, every clip cuts: not asked either.
        assert!(
            plan_schema(&pa(1), 0)["properties"]["scenes"]["items"]["properties"]["clips"]["items"]
                ["properties"]
                .get("join")
                .is_none()
        );
        let mut one_clip = plan(vec![(10.0, Cut), (10.0, Continue)]);
        settle_joins(&mut one_clip, &pa(1));
        assert_eq!(one_clip, plan(vec![(10.0, Cut), (10.0, Cut)]));
    }

    /// The plan paces each clip moment by moment: a clip runs as long as its moments, its
    /// lines are theirs, and each line has the time to be said.
    #[test]
    fn a_clip_runs_as_long_as_its_moments() {
        let reply = r#"{"story":"s","style":"x","cast":[{"name":"Ruth","look":"oilskin","voice":"low"}],
            "scenes":[{"title":"Dock","place":"a dock","blocking":"b","music":"none","changes":[],
            "clips":[{"in_view":["Ruth"],"moments":[
                {"secs":2,"do":"Ruth looks out to sea."},
                {"secs":2.5,"do":"","line":{"who":"Ruth","words":"They're not coming back."}},
                {"secs":1,"do":"She turns away.","line":{"who":"Ruth","words":"."}}]}]}]}"#;
        let mut allow = pa(2);
        allow.shortest = 4.0;
        allow.longest = 8.0;
        allow.paced = true;
        let mut p = parse_plan(reply, &[]).unwrap();
        settle_plan(&mut p, &allow);
        let c = &p.scenes[0].clips[0];
        assert_eq!(c.seconds, 5.5);
        assert_eq!(c.action, "Ruth looks out to sea. She turns away.");
        assert_eq!(c.lines.len(), 1, "a wordless line is none");
        assert!(c.moments[2].line.is_none());
        assert_eq!(check_plan(&p, &allow), None);
        assert!(
            plan_text(&p, 0).contains("- (2.5 s) Ruth: \"They're not coming back.\""),
            "{}",
            plan_text(&p, 0)
        );
        // Not asked for what the moments give.
        let clip = &plan_schema(&allow, 0)["properties"]["scenes"]["items"]["properties"]["clips"]
            ["items"];
        assert!(clip["properties"].get("seconds").is_none());
        assert!(
            clip["properties"]["moments"]["items"]["properties"]
                .get("secs")
                .is_some()
        );
        // A line rushed in its moment gets the time it takes to say.
        let mut rushed = p.clone();
        rushed.scenes[0].clips[0].moments[1].secs = 0.5;
        settle_plan(&mut rushed, &allow);
        assert_eq!(rushed.scenes[0].clips[0].moments[1].secs, 1.5);
        assert_eq!(check_plan(&rushed, &allow), None);
        // Moments longer than a clip runs: split between them, the rest carrying on.
        let mut long = p.clone();
        long.scenes[0].clips[0].moments[0].secs = 9.0;
        settle_plan(&mut long, &allow);
        let parts = &long.scenes[0].clips;
        assert_eq!(parts.len(), 2);
        assert_eq!((parts[0].seconds, parts[1].seconds), (9.0, 3.5));
        assert_eq!((parts[0].join, parts[1].join), (Join::Cut, Join::Continue));
        assert_eq!(parts[1].lines.len(), 1);
        assert_eq!(check_plan(&long, &allow).unwrap().kinds, vec!["length"]);
        // Most of the script's spoken lines left out: said which. (Scene headings, notes and
        // sound words aren't lines.)
        let script = "INT. DOCK - NIGHT\nNote: rain.\n\nRUTH: (quietly) They're not coming back.\nRUTH: *Thud.* We go at dawn, all of us.\nRUTH: Bring the lamp, then.\n";
        let lost = lost_lines(&p, script).expect("two of three lost");
        assert_eq!(lost.kinds, vec!["lines"]);
        assert!(lost.text.contains("Bring the lamp") && !lost.text.contains("coming back"));
        assert_eq!(lost_lines(&p, "RUTH: They're not coming back."), None);
        assert_eq!(lost_lines(&p, "They stand in the rain."), None);
        // Lines under their speaker's name come on its row.
        let laid = "INT. DOCK - NIGHT\nRain.\n\nRUTH:\n(quietly)\nWe go.\nAll of us.\n\n**ILSE BRANDT** (off)\nNot yet.\n\nShe waits.\n\nFADE OUT.\n";
        let laid = one_row_lines(laid);
        let told: Vec<_> = spoken(&laid)
            .into_iter()
            .map(|l| (l.who, l.words))
            .collect();
        assert_eq!(
            told,
            vec![
                ("RUTH".to_string(), "We go. All of us.".to_string()),
                ("ILSE BRANDT".to_string(), "Not yet.".to_string())
            ]
        );
        assert!(laid.starts_with("INT. DOCK - NIGHT\nRain.\n") && laid.ends_with("FADE OUT."));
        // A script's lines are numbered; the plan names them, and each is said once.
        let script = "INT. DOCK: NIGHT\nRain.\nRUTH: (quietly) They're not \"coming\" back.\nHer hand: still.\nIlse Brandt: \"Then we go.\"";
        let lines = spoken(script);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].words, "They're not \"coming\" back.");
        assert_eq!(
            (lines[1].who.as_str(), lines[1].words.as_str()),
            ("Ilse Brandt", "Then we go.")
        );
        assert!(numbered(script).contains("\n[1] RUTH:") && numbered(script).contains("[2] Ilse"));
        let by_number = r#"{"story":"s","style":"","cast":[],"scenes":[{"title":"t","place":"p","blocking":"b","music":"none","changes":[],"clips":[{"seconds":6,"join":"cut","in_view":["Ruth"],"moments":[{"secs":2,"do":"a","line":2},{"secs":2,"do":"b","line":0},{"secs":2,"do":"c","line":2},{"secs":2,"do":"d","line":9}]}]}]}"#;
        let q = parse_plan(by_number, &lines).unwrap();
        let m = &q.scenes[0].clips[0].moments;
        assert_eq!(m[0].line.as_ref(), Some(&lines[1]));
        assert!(m[1..].iter().all(|m| m.line.is_none()));
        // Names as the cast has them, without stray brackets.
        let mut odd = p.clone();
        let c = &mut odd.scenes[0].clips[0];
        c.in_view = vec![
            "Ruth".into(),
            "RUTH ],.".into(),
            "the tablet ],.".into(),
            "]".into(),
            "secs1".into(),
        ];
        c.moments[0].act = "She taps the tablet.".into();
        c.moments[1].line = Some(PlanLine {
            who: "RUTH".into(),
            words: "Go.".into(),
        });
        settle_plan(&mut odd, &allow);
        let c = &odd.scenes[0].clips[0];
        assert_eq!(c.in_view, vec!["Ruth", "the tablet"]);
        assert_eq!(c.moments[1].line.as_ref().unwrap().who, "Ruth");
        // Unpaced: the clip's own length, no moment lengths asked.
        allow.paced = false;
        let clip = &plan_schema(&allow, 0)["properties"]["scenes"]["items"]["properties"]["clips"]
            ["items"];
        assert!(clip["properties"].get("seconds").is_some());
        assert!(
            clip["properties"]["moments"]["items"]["properties"]
                .get("secs")
                .is_none()
        );
    }

    #[test]
    fn a_look_changes_from_the_scene_that_changes_it() {
        let mut p = plan(vec![(10.0, Join::Cut)]);
        p.scenes.push(PlanScene {
            changes: vec![PlanLook {
                name: "Ruth".into(),
                look: "a torn, soaked oilskin".into(),
            }],
            ..PlanScene::default()
        });
        assert_eq!(p.look_at("Ruth", 0), "a yellow oilskin");
        assert_eq!(
            p.look_at("Ruth", 1),
            "a yellow oilskin. Now: a torn, soaked oilskin."
        );
        assert_eq!(p.look_at("Ilse", 1), "a navy peacoat");
    }

    fn out(json: &str) -> ClipOut {
        parse(json).unwrap()
    }

    fn ca() -> ClipAllow {
        ClipAllow {
            seconds: 4.0,
            shots: 3,
            names: vec![],
            lines: vec![],
        }
    }

    #[test]
    fn only_words_said_aloud_are_a_line() {
        assert_eq!(aloud("(sound of chewing, biting)."), "");
        assert_eq!(aloud("[sighs]"), "");
        assert_eq!(aloud("(sighs) Not yet."), "Not yet.");
        assert_eq!(aloud("Not *yet*."), "Not yet.");
        assert_eq!(aloud("We go now."), "We go now.");
        assert_eq!(cuts_to("The dock, close."), "the dock, close.");
        assert_eq!(cuts_to("Close on Ruth."), "Close on Ruth.");
        // How: not the voice in general over again.
        let voice = "A young woman's voice, bright, precise, tired.";
        assert_eq!(manner("bright, precise, tired", voice), "");
        assert_eq!(manner("bright, close to tears.", voice), "close to tears");
        assert_eq!(manner("quietly", ""), "quietly");
    }

    #[test]
    fn a_script_is_taken_after_its_editors_notes() {
        let body = "She lights the lamp and waits for the boat. ".repeat(8);
        let plain = parse_script(&body).unwrap();
        assert_eq!(plain, body.trim());
        for mark in ["SCRIPT", "**SCRIPT**", "Script:"] {
            let r = format!("The script just stops.\nThe pouch is unused.\n\n{mark}\n\n{body}");
            assert_eq!(parse_script(&r).unwrap(), plain, "{mark}");
        }
        assert!(parse_script("SCRIPT\n").is_err());
    }

    #[test]
    fn a_clip_is_checked_on_its_shots_speech_and_detail() {
        let words = "word ".repeat(80);
        let good = format!(
            r#"{{"shots":[{{"at":0,"in_view":["Ruth"],"opens":"Wide. {words}","steps":[{{"do":"Ruth turns.","line":{{"who":"Ruth","how":"quietly","words":"we go"}}}}]}},{{"at":2,"in_view":["Ruth"],"opens":"Close.","steps":[{{"do":"She nods."}}]}}],"sound":"rain","ends":"Ruth at the rail","what":"Ruth goes"}}"#
        );
        assert_eq!(check(&out(&good), &ca()), None);
        // Out of order, past its end; a speaker out of view; too thin.
        let bad = r#"{"shots":[{"at":0,"in_view":[],"opens":"Wide.","steps":[{"do":"x","line":{"who":"Ruth","how":"","words":"we go"}}]},{"at":5,"in_view":[],"opens":"c","steps":[{"do":"y"}]}],"sound":"","ends":"","what":""}"#;
        assert_eq!(
            check(&out(bad), &ca()).unwrap().kinds,
            vec!["shots", "speaker_not_in_view", "detail"]
        );
        // More words than four seconds hold.
        let chatty = good.replace("we go", &"talk ".repeat(20));
        assert_eq!(check(&out(&chatty), &ca()).unwrap().kinds, vec!["speech"]);
        assert!(parse(r#"{"shots":[]}"#).is_err());
        // A line the plan gives it must be there.
        let mut planned = ca();
        planned.lines = vec![PlanLine {
            who: "Ilse".into(),
            words: "not yet".into(),
        }];
        assert_eq!(check(&out(&good), &planned).unwrap().kinds, vec!["lines"]);
        planned.lines[0].who = "ruth".into();
        assert_eq!(check(&out(&good), &planned), None);
        // A "line" with no words in it is no line.
        let mute = good.replace("we go", ".");
        let o = out(&mute);
        assert!(o.shots[0].steps[0].line.is_none());
        assert_eq!(check(&o, &ca()), None);
    }

    fn text() -> ClipText {
        let o = out(
            r#"{"shots":[{"at":0,"in_view":["Ruth","Ilse Brandt"],"opens":"A wide shot of the dock; Ruth on the left, Ilse Brandt on the right.","steps":[{"do":"Ruth turns to Ilse Brandt.","line":{"who":"Ruth","how":"quietly","words":"we go now"}}]},{"at":4.5,"in_view":["Ilse Brandt"],"opens":"a close-up of Ilse Brandt.","steps":[{"do":"Ilse Brandt frowns.","line":{"who":"Ilse Brandt","how":"sharply","words":"Not yet"}}]}],"sound":"Rain on planks.","ends":"Both at the rail.","what":"They argue"}"#,
        );
        clip_text(&plan(vec![(8.0, Join::Cut)]), 0, &o, 8.0)
    }

    #[test]
    fn a_clip_goes_in_the_video_models_own_format() {
        let t = text();
        assert_eq!(t.in_view(), vec!["Ruth", "Ilse Brandt"]);
        assert_eq!(t.speakers(), vec!["Ruth", "Ilse Brandt"]);
        let labels = Labels {
            frame: Some("<Picture 1>".into()),
            pictures: vec![
                ("Ruth".into(), "<Picture 2>".into(), String::new()),
                (
                    "Ilse Brandt".into(),
                    "<Picture 3>".into(),
                    "face only".into(),
                ),
            ],
            voices: vec![("Ilse Brandt".into(), "<Audio 1>".into())],
        };
        let p = render(&t, &labels);
        for want in [
            "subject_definitions:\n<Picture 1> is the first frame of [Shot 1].",
            "<Subject 1> is Ruth as shown in <Picture 2>. a yellow oilskin.",
            "<Subject 2> is Ilse Brandt, from <Picture 3> (face only). a navy peacoat.",
            "<Audio 1> is the voice-timbre reference for <Subject 2> (S2).",
            "summary:\n[keyframe completion + reference generation + audio reference] The target video starts exactly from <Picture 1> and continues the same shot: Ruth waits.",
            "<Subject 1> (appears in [Shot 1]): fully_preserved - as in <Picture 2>.",
            "<Subject 2> (appears in [Shot 1], [Shot 2]): fully_preserved - face only from <Picture 3>.",
            "detailed_description:\nwatercolor\n[Shot 1] The shot begins from <Picture 1>. A wide shot",
            // The plan's voice in words; the reference voice by its label.
            "<Subject 1> (S1), in a dry, low voice, says quietly, <d>[English] we go now.</d>",
            "[Shot 2] At 00:04.500, the shot cuts to a close-up of Ilse Brandt.",
            "<Subject 2> (S2), in the voice of <Audio 1>, says sharply, <d>[English] Not yet.</d>",
            "overall_soundscape:\nRain on planks.",
            "non_diegetic_music:\nN/A",
        ] {
            assert!(p.contains(want), "missing {want:?} in:\n{p}");
        }
        // Looks are never a "Name: look" line (read as speech).
        assert!(!p.contains("Ruth: a yellow"), "{p}");
        // A cut with no references: no frame, and still the subjects.
        let p = render(&t, &Labels::default());
        assert!(
            p.starts_with("subject_definitions:\n<Subject 1> is Ruth."),
            "{p}"
        );
        assert!(p.contains("[reference generation] Ruth waits."), "{p}");
        // Another video model: plain words, looks as sentences.
        let plain = render_plain(&t);
        assert!(
            plain.contains("Ruth looks like this: a yellow oilskin"),
            "{plain}"
        );
        assert!(
            plain.contains("At 4.5 seconds, cut to: a close-up"),
            "{plain}"
        );
    }

    /// The storyteller of a movie is never given a story's guide to pictures (it's all
    /// video), but is given the author's other directions.
    #[test]
    fn a_movie_is_not_told_the_picture_guide() {
        use crate::model::{PromptRev, Record};
        let mut g = Graph::default();
        for (id, text) in [
            (STORY_PROMPT, "A keeper and a lamp."),
            (MEDIA_PROMPT, "PICTURE GUIDE: change the picture often."),
            ("d1", "Keep it quiet."),
        ] {
            g.apply(Record::Prompt(PromptRev {
                id: id.into(),
                rev: format!("r-{id}"),
                anchor: None,
                scope: Scope::FromHere,
                text: text.into(),
                at: 1,
            }));
        }
        let sys = plan_chat(&g, &[], None, &pa(2), "").system;
        assert!(sys.contains("A keeper and a lamp."));
        assert!(sys.contains("Keep it quiet."));
        assert!(!sys.contains("PICTURE GUIDE"), "{sys}");
    }

    #[test]
    fn an_mp4s_index_goes_first() {
        fn bx(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
            let mut v = ((body.len() + 8) as u32).to_be_bytes().to_vec();
            v.extend_from_slice(kind);
            v.extend_from_slice(body);
            v
        }
        let ftyp = bx(b"ftyp", b"isom\0\0\0\0");
        let data = b"FRAME-ONE-FRAME2";
        let mdat = bx(b"mdat", data);
        // One chunk, at the start of mdat's data.
        let at = (ftyp.len() + 8) as u32;
        let mut stco = vec![0u8; 4];
        stco.extend_from_slice(&1u32.to_be_bytes());
        stco.extend_from_slice(&at.to_be_bytes());
        let mvhd = {
            let mut b = vec![0u8; 12];
            b.extend_from_slice(&1000u32.to_be_bytes());
            b.extend_from_slice(&5000u32.to_be_bytes());
            bx(b"mvhd", &b)
        };
        let trak = bx(
            b"trak",
            &bx(b"mdia", &bx(b"minf", &bx(b"stbl", &bx(b"stco", &stco)))),
        );
        let moov = bx(b"moov", &[mvhd, trak].concat());
        let file = [ftyp.clone(), mdat.clone(), moov.clone()].concat();
        let out = faststart(&file).unwrap();
        assert_eq!(out.len(), file.len());
        assert_eq!(&out[ftyp.len() + 4..ftyp.len() + 8], b"moov");
        // The chunk offset now points at the same bytes.
        let i = out.windows(4).position(|w| w == b"stco").unwrap();
        let off = u32::from_be_bytes(out[i + 12..i + 16].try_into().unwrap()) as usize;
        assert_eq!(&out[off..off + data.len()], data);
        assert_eq!(mp4_secs(&out), Some(5.0));
        // Already in front, or not an mp4: left as it is.
        assert_eq!(faststart(&out), None);
        assert_eq!(faststart(b"not an mp4 at all"), None);
    }

    #[test]
    fn only_a_clip_with_a_video_is_carried_on() {
        use crate::model::{Beat, Clip, Media, MediaStatus, Next, StateOps};
        let mut g = Graph::default();
        let mut shown = |id: &str, kind: MediaKind, clip: bool| {
            g.beats.insert(
                id.into(),
                Beat {
                    id: id.into(),
                    origin: None,
                    epoch: 0,
                    lines: vec![],
                    show: Show::New {
                        media: format!("m-{id}"),
                    },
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
                    outline: None,
                    arc_chat: None,
                    script: None,
                    moment: vec![],
                    back: None,
                    clip: clip.then(Clip::default),
                    took_secs: None,
                    voices: vec![],
                    sounds: vec![],
                    scene: None,
                    ends_scene: false,
                    sheet: Default::default(),
                },
            );
            g.media.insert(
                format!("m-{id}"),
                Media {
                    made: Default::default(),
                    after: None,
                    id: format!("m-{id}"),
                    kind,
                    status: MediaStatus::Ready,
                    blob: None,
                    last_frame: None,
                    mime: None,
                    caption: String::new(),
                    objects: vec![],
                    prompt: String::new(),
                    refs: vec![],
                    width: 640,
                    height: 352,
                    beat: Some(id.into()),
                    error: None,
                    at: 0,
                    detailed: true,
                    seconds: Some(5.0),
                    made_secs: None,
                    audio: None,
                },
            );
        };
        shown("screen", MediaKind::Image, false);
        shown("clip", MediaKind::Video, true);
        let hop = |b: &str| Hop {
            beat: b.into(),
            exit: None,
        };
        // A story's screen left from before the kind was switched starts nothing.
        assert!(!allow(&g, &[hop("screen")], None).cont);
        assert!(allow(&g, &[hop("clip")], None).cont);
    }
}
