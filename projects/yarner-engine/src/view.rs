//! What clients see: serializable views of beats, playthroughs, the map and setup.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::model::*;
use crate::plays::{Play, Plays};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MediaView {
    pub id: MediaId,
    pub kind: MediaKind,
    pub status: MediaStatus,
    pub mime: Option<String>,
    pub caption: String,
    pub width: u32,
    pub height: u32,
    /// The take on screen (tried again / put back): changes when the picture does.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub take: u32,
    /// How long it took to make (seconds; none for what was made before this was kept).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub took_secs: Option<f32>,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

/// Edit mode: how a picture or video was made, and its earlier takes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MediaAbout {
    pub id: MediaId,
    pub kind: MediaKind,
    pub status: MediaStatus,
    /// What the storyteller (or its shot step) asked for.
    pub asked: String,
    /// What went to the generator for the take on screen (none: made before prompts
    /// were kept, or not made yet).
    pub sent: Option<Sent>,
    /// Being made again (the take on screen stays until the new one is made).
    pub redoing: bool,
    /// The author's own prompt it's being made again with.
    pub redo_prompt: Option<String>,
    /// The last try again failed.
    pub redo_failed: Option<String>,
    /// Earlier takes, oldest first: the prompt each was made from, when kept.
    pub earlier: Vec<Option<String>>,
    pub error: Option<String>,
}

impl MediaAbout {
    pub fn of(m: &Media) -> Self {
        Self {
            id: m.id.clone(),
            kind: m.kind,
            status: m.status,
            asked: m.prompt.clone(),
            sent: m.made.sent.clone(),
            redoing: m.made.redo.is_some(),
            redo_prompt: m.made.redo.as_ref().and_then(|r| r.prompt.clone()),
            redo_failed: m.made.redo_failed.clone(),
            earlier: m
                .made
                .earlier
                .iter()
                .map(|t| t.sent.as_ref().map(|s| s.prompt.clone()))
                .collect(),
            error: m.error.clone(),
        }
    }
}

impl MediaView {
    pub fn of(m: &Media) -> Self {
        Self {
            id: m.id.clone(),
            kind: m.kind,
            status: m.status,
            mime: m.mime.clone(),
            caption: m.caption.clone(),
            width: m.width,
            height: m.height,
            take: m.made.tries,
            took_secs: m.made.took_secs,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ChoiceView {
    pub label: String,
    /// One the player wrote themselves.
    #[serde(default)]
    pub own: bool,
    /// The screen behind it is ready: its beat is written and its picture painted.
    pub ready: bool,
    /// Its beat is being written.
    pub generating: bool,
    /// Its beat is written; its picture is being painted (or waits its turn).
    #[serde(default)]
    pub painting: bool,
    /// What's being made for it is a video (with `painting`).
    #[serde(default)]
    pub filming: bool,
    /// Its picture is made; its voices or sounds are being made.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub voicing: bool,
    /// How far its picture or video is, 0..1, while it's being made.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<f32>,
    /// What's made for it failed and is tried again shortly.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub retrying: bool,
    /// Waiting its turn: where it stands in line (1 = next), when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    /// Started, but the backend is still loading the model that makes it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub loading: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum NextView {
    Continue {
        ready: bool,
        generating: bool,
        #[serde(default)]
        painting: bool,
        #[serde(default)]
        filming: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        voicing: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        progress: Option<f32>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        retrying: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        line: Option<u32>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        loading: bool,
    },
    Choices {
        choices: Vec<ChoiceView>,
    },
    End,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BeatView {
    pub id: BeatId,
    pub lines: Vec<Line>,
    /// Media this beat itself shows (`None`: keep what's on screen).
    pub shows: Option<MediaView>,
    /// What's on screen at this beat (its own media or held from earlier).
    pub screen: Option<MediaView>,
    pub label: Option<String>,
    pub next: NextView,
    pub pending: bool,
    pub stale: bool,
    pub seen: bool,
    pub epoch: u32,
    /// Index among the versions behind the exit that led here, and how many there are.
    pub version: usize,
    pub versions: Vec<BeatId>,
    /// At this decision the player may write their own choice.
    #[serde(default)]
    pub own_choices: bool,
    /// Each line's spoken clip, when made (by line; `None`: not spoken).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub voices: Vec<Option<MediaId>>,
    /// Sounds it plays (made ones only).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sounds: Vec<SoundCue>,
    /// The background sound playing on this screen (started here or earlier in the scene).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ambience: Option<MediaId>,
    /// How long what this screen made took.
    #[serde(default, skip_serializing_if = "Took::is_empty")]
    pub took: Took,
}

/// How long a screen's parts took to make (seconds; none for what was made before this
/// was kept).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Took {
    /// Its words (a movie's clip: its prompt and particulars).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub writing: Option<f32>,
    /// Its own picture or video.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screen: Option<f32>,
    /// Its spoken lines, in order (made ones only).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub voices: Vec<f32>,
    /// Its sounds, in order (made ones only).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sounds: Vec<f32>,
}

impl Took {
    pub fn is_empty(&self) -> bool {
        self == &Took::default()
    }

    pub fn of(g: &Graph, b: &Beat) -> Self {
        let took = |m: &MediaId| g.media.get(m).and_then(|x| x.made.took_secs);
        Took {
            writing: b.took_secs,
            screen: match &b.show {
                Show::New { media } => took(media),
                _ => None,
            },
            voices: b.voices.iter().flatten().filter_map(took).collect(),
            sounds: b.sounds.iter().filter_map(|c| took(&c.media)).collect(),
        }
    }
}

/// Share of a beat's voices and sounds made (or given up on), 0..1.
pub fn audio_done(g: &Graph, b: &Beat) -> Option<f32> {
    let all: Vec<&MediaId> = b.audio().collect();
    if all.is_empty() {
        return None;
    }
    let done = all.iter().filter(|m| media_settled(g, m)).count();
    Some(done as f32 / all.len() as f32)
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlayView {
    pub id: String,
    pub name: String,
    pub beat: Option<BeatView>,
    pub depth: usize,
    pub favor: Option<usize>,
    /// Being regenerated in place right now.
    pub regenerating: bool,
    /// Nothing to show yet (story not started and the opening beat isn't ready).
    pub waiting_for_start: bool,
    /// Before the opening is on screen: what's being made for it ("writing" or
    /// "painting"/"filming") and how far it is (0..1, when known).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opening: Option<(String, Option<f32>)>,
    pub state: Vec<(String, String)>,
    /// The scene the reader is in, as planned: (what, text) rows.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scene: Vec<(String, String)>,
    /// The story still to come as outlined, for the author (it gives the story away).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outline: Option<String>,
    /// Recent dialog on this path, oldest first (history screen).
    pub history: Vec<HistoryEntry>,
    /// While waiting for the next beat: its lines written so far.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft: Option<Vec<Line>>,
    /// The story's picture size (its shape: the play screen keeps it).
    #[serde(default)]
    pub frame: (u32, u32),
    /// Part of this path was deleted: how many screens from the start are still there
    /// (the closest remaining is the last of them).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deleted: Option<usize>,
    /// The story is marked finished: what isn't written stays unwritten.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub finished: bool,
}

/// Something that failed, kept in view until it's dealt with.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Problem {
    /// What it was: "picture", "video", "voice", "sound", "song" or "writing".
    pub what: String,
    /// The picture, video or audio (none: the writing).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media: Option<MediaId>,
    /// The screen it's for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub beat: Option<BeatId>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub caption: String,
    /// Why, as the generator said it.
    pub why: String,
    /// Given up on: nothing more is made until the author says what to do. Else it's
    /// tried again by itself.
    pub stopped: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub index: usize,
    pub beat: BeatId,
    pub lines: Vec<Line>,
    pub chose: Option<String>,
}

pub type GenBusy<'a> = &'a dyn Fn(&str, u32, usize) -> bool;

pub fn beat_view(g: &Graph, plays: &Plays, b: &Beat, path: &[Hop], busy: GenBusy) -> BeatView {
    // (written, picture made, it's a video, voices and sounds made). A screen written
    // before a setup change is shown as written: edits apply only to new screens.
    let behind = |exit: usize| match g.follow(&b.id, exit, None) {
        Some(c) => {
            let video = match &c.show {
                Show::New { media } | Show::Reuse { media } => g
                    .media
                    .get(media)
                    .is_some_and(|m| m.kind == MediaKind::Video),
                Show::Keep => false,
            };
            let painted = match &c.show {
                Show::Keep => true,
                Show::New { media } | Show::Reuse { media } => media_settled(g, media),
            };
            (true, painted, video, !sound_pending(g, c))
        }
        None => (false, false, false, false),
    };
    let next = match &b.next {
        Next::End => NextView::End,
        Next::Choices { choices, .. } => NextView::Choices {
            choices: choices
                .iter()
                .enumerate()
                .map(|(i, c)| {
                    let (written, painted, video, voiced) = behind(i);
                    ChoiceView {
                        label: c.label.clone(),
                        own: c.own,
                        ready: written && painted && voiced,
                        generating: busy(&b.id, b.epoch, i),
                        painting: written && !painted,
                        filming: written && !painted && video,
                        voicing: written && painted && !voiced,
                        progress: None,
                        retrying: false,
                        line: None,
                        loading: false,
                    }
                })
                .collect(),
        },
        // (An earlier pick deciding it is no question to the reader: it just goes on.)
        Next::Continue | Next::Rejoin { .. } | Next::Depends { .. } => {
            let x = crate::model::decided_exit(g, path).unwrap_or(0);
            let (written, painted, video, voiced) = behind(x);
            NextView::Continue {
                ready: written && painted && voiced,
                generating: busy(&b.id, b.epoch, x),
                painting: written && !painted,
                filming: written && !painted && video,
                voicing: written && painted && !voiced,
                progress: None,
                retrying: false,
                line: None,
                loading: false,
            }
        }
    };
    let shows = match &b.show {
        Show::Keep => None,
        Show::Reuse { media } | Show::New { media } => g.media.get(media).map(MediaView::of),
    };
    let screen = if path.is_empty() {
        shows.clone()
    } else {
        showing_at(g, path).map(MediaView::of)
    };
    let (version, versions) = match &b.origin {
        Some((from, _, exit)) => {
            let vs = g.versions(from, *exit).to_vec();
            (vs.iter().position(|v| v == &b.id).unwrap_or(0), vs)
        }
        // The opening: its versions too (forks of it).
        None => {
            let vs = if g.openings.is_empty() {
                vec![b.id.clone()]
            } else {
                g.openings.clone()
            };
            (vs.iter().position(|v| v == &b.id).unwrap_or(0), vs)
        }
    };
    BeatView {
        own_choices: matches!(b.next, Next::Choices { .. })
            && Resolver::new(g, path, None).settings().story.own_choices,
        id: b.id.clone(),
        took: Took::of(g, b),
        lines: b.lines.clone(),
        shows,
        screen,
        label: b.label.clone(),
        next,
        pending: b.pending,
        stale: !path.is_empty() && is_stale(g, path),
        seen: plays.seen.contains(&b.id),
        epoch: b.epoch,
        version,
        versions,
        voices: b
            .voices
            .iter()
            .map(|v| {
                v.clone().filter(|m| {
                    g.media
                        .get(m)
                        .is_some_and(|x| x.status == MediaStatus::Ready)
                })
            })
            .collect(),
        sounds: b
            .sounds
            .iter()
            .filter(|c| {
                g.media
                    .get(&c.media)
                    .is_some_and(|x| x.status == MediaStatus::Ready)
            })
            .cloned()
            .collect(),
        ambience: if path.is_empty() {
            ambience_at(
                g,
                &[Hop {
                    beat: b.id.clone(),
                    exit: None,
                }],
            )
        } else {
            ambience_at(g, path)
        }
        .map(|m| m.id.clone()),
    }
}

pub fn play_view(
    g: &Graph,
    plays: &Plays,
    p: &Play,
    favor: Option<usize>,
    busy: GenBusy,
    rerunning: &dyn Fn(&str) -> bool,
) -> PlayView {
    let beat = p
        .path
        .last()
        .and_then(|h| g.beats.get(&h.beat))
        .map(|b| beat_view(g, plays, b, &p.path, busy));
    let from = p.path.len().saturating_sub(60);
    let history = p.path[from..]
        .iter()
        .enumerate()
        .filter_map(|(i, h)| {
            let b = g.beats.get(&h.beat)?;
            let chose = match (&b.next, h.exit) {
                (Next::Choices { choices, .. }, Some(e)) => choices.get(e).map(|c| c.label.clone()),
                _ => None,
            };
            Some(HistoryEntry {
                index: from + i,
                beat: b.id.clone(),
                lines: b.lines.clone(),
                chose,
            })
        })
        .collect();
    PlayView {
        id: p.id.clone(),
        name: p.name.clone(),
        regenerating: p.path.last().is_some_and(|h| rerunning(&h.beat)),
        beat,
        depth: p.path.len(),
        favor,
        waiting_for_start: p.path.is_empty(),
        opening: None,
        // The state sheet, one row per who or what.
        state: crate::model::sheet_at(g, &p.path)
            .into_iter()
            .map(|(k, a)| {
                let v: Vec<String> = a.into_iter().map(|(x, y)| format!("{x}: {y}")).collect();
                (k, v.join("; "))
            })
            .collect(),
        scene: scene_rows(g, &p.path),
        outline: (!crate::movie::is_movie(g))
            .then(|| crate::script::outline_at(g, &p.path))
            .flatten()
            .map(str::to_string),
        history,
        draft: None,
        deleted: None,
        finished: false,
        frame: {
            let s = Resolver::new(g, &p.path, None).settings();
            (s.width, s.height)
        },
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MapNode {
    pub id: BeatId,
    pub label: Option<String>,
    pub excerpt: String,
    pub thumb: Option<MediaId>,
    /// The thumb is a video (the map marks it; its tile is a frame of it).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub video: bool,
    pub pending: bool,
    pub seen: bool,
    pub on_path: bool,
    pub ending: bool,
    /// Index on the current path, if on it.
    pub path_index: Option<usize>,
    /// Its picture, video or voices being made right now (each kind once).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub making: Vec<MediaKind>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MapEdge {
    pub from: BeatId,
    pub exit: usize,
    pub to: BeatId,
    pub label: Option<String>,
    /// Rejoins an existing line.
    pub rejoin: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MapView {
    pub root: Option<BeatId>,
    /// Every version of the opening (the root first).
    #[serde(default)]
    pub openings: Vec<BeatId>,
    pub nodes: Vec<MapNode>,
    pub edges: Vec<MapEdge>,
    /// Exits being generated or lined up to be.
    pub generating: Vec<(BeatId, usize)>,
    /// Of those, the ones being written right now.
    #[serde(default)]
    pub writing: Vec<(BeatId, usize)>,
    /// Options not written yet (an exit with no beat behind it): the map shows them,
    /// so a choice with one side written doesn't look like a plain line on.
    #[serde(default)]
    pub unwritten: Vec<(BeatId, usize)>,
}

/// What's being made, for the map: exits wanted or lined up, those being written now,
/// and media being made now.
#[derive(Clone, Debug, Default)]
pub struct MapBusy {
    pub generating: HashSet<(BeatId, usize)>,
    pub writing: HashSet<(BeatId, usize)>,
    pub making: HashSet<MediaId>,
}

pub fn map_view(g: &Graph, plays: &Plays, path: &[Hop], busy: &MapBusy) -> MapView {
    let reach = g.reachable();
    let idx: std::collections::HashMap<&str, usize> = path
        .iter()
        .enumerate()
        .map(|(i, h)| (h.beat.as_str(), i))
        .collect();
    let mut nodes: Vec<MapNode> = reach
        .iter()
        .filter_map(|id| g.beats.get(id))
        .map(|b| {
            let mut screen: Vec<Hop> = vec![];
            if let Some(i) = idx.get(b.id.as_str()) {
                screen = path[..=*i].to_vec();
            }
            // (Not before it's made: there's nothing to fetch yet.)
            let made = |m: &String| {
                g.media
                    .get(m)
                    .is_some_and(|m| m.status == crate::model::MediaStatus::Ready)
            };
            let thumb = match &b.show {
                Show::Reuse { media } | Show::New { media } => Some(media.clone()),
                // Off the current path too: the picture still up from the beats it came
                // from (2026-11-21 alpha: such beats were gray blocks on the map).
                Show::Keep => showing_at(g, &screen).map(|m| m.id.clone()).or_else(|| {
                    let mut cur = b;
                    for _ in 0..64 {
                        let (from, _, _) = cur.origin.as_ref()?;
                        cur = g.beats.get(from)?;
                        if let Show::Reuse { media } | Show::New { media } = &cur.show
                            && g.media
                                .get(media)
                                .is_some_and(|m| m.status != crate::model::MediaStatus::Failed)
                        {
                            return Some(media.clone());
                        }
                    }
                    None
                }),
            }
            .filter(made);
            // Plays a video itself (a beat held on one's last frame isn't one).
            let video = match &b.show {
                Show::Reuse { media } | Show::New { media } => g
                    .media
                    .get(media)
                    .is_some_and(|m| m.kind == MediaKind::Video),
                Show::Keep => false,
            };
            MapNode {
                id: b.id.clone(),
                label: b.label.clone(),
                excerpt: b
                    .lines
                    .first()
                    .map(|l| l.text.chars().take(80).collect())
                    .unwrap_or_default(),
                thumb,
                video,
                pending: b.pending,
                seen: plays.seen.contains(&b.id),
                on_path: idx.contains_key(b.id.as_str()),
                ending: matches!(b.next, Next::End),
                path_index: idx.get(b.id.as_str()).copied(),
                making: {
                    let own = match &b.show {
                        Show::New { media } => Some(media),
                        _ => None,
                    };
                    let mut kinds: Vec<MediaKind> = own
                        .into_iter()
                        .chain(b.voices.iter().flatten())
                        .chain(b.sounds.iter().map(|s| &s.media))
                        .filter(|m| busy.making.contains(*m))
                        .filter_map(|m| g.media.get(m).map(|m| m.kind))
                        .collect();
                    kinds.sort_by_key(|k| *k as u8);
                    kinds.dedup();
                    kinds
                },
            }
        })
        .collect();
    nodes.sort_by_key(|n| g.beats[&n.id].at);
    let mut edges = Vec::new();
    let mut unwritten = Vec::new();
    for id in &reach {
        let b = &g.beats[id];
        for exit in 0..b.next.exits() {
            if g.versions(id, exit).is_empty() {
                unwritten.push((id.clone(), exit));
            }
            for to in g.versions(id, exit) {
                edges.push(MapEdge {
                    from: id.clone(),
                    exit,
                    to: to.clone(),
                    label: match &b.next {
                        Next::Choices { choices, .. } => choices.get(exit).map(|c| c.label.clone()),
                        Next::Depends { ways, .. } => ways.get(exit).cloned(),
                        _ => None,
                    },
                    // (Or where the ways of a choice meet, first written from another.)
                    rejoin: matches!(b.next, Next::Rejoin { .. })
                        || b.back.is_some()
                            && g.beats
                                .get(to)
                                .and_then(|t| t.origin.as_ref())
                                .is_some_and(|o| &o.0 != id),
                });
            }
        }
    }
    edges.sort_by(|a, b| (&a.from, a.exit, &a.to).cmp(&(&b.from, b.exit, &b.to)));
    let mut generating: Vec<(BeatId, usize)> = busy.generating.iter().cloned().collect();
    generating.sort();
    let mut writing: Vec<(BeatId, usize)> = busy.writing.iter().cloned().collect();
    writing.sort();
    unwritten.sort();
    MapView {
        root: g.root.clone(),
        openings: g.openings.clone(),
        nodes,
        edges,
        generating,
        writing,
        unwritten,
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PromptView {
    pub id: String,
    pub rev: RevId,
    pub text: String,
    pub anchor: Anchor,
    pub scope: Scope,
    /// Revisions of this prompt on the current path, oldest first.
    pub history: Vec<PromptRev>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ObjectView {
    pub id: String,
    pub rev: RevId,
    pub name: String,
    pub description: String,
    pub refs: Vec<(RefImage, Option<MediaView>)>,
    pub talks: bool,
    pub voice: Option<Voice>,
    /// The voice's clips as they stand (made, being made, failed), by delivery.
    pub clips: Vec<Option<MediaView>>,
    pub anchor: Anchor,
    pub history: Vec<ObjectRev>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SetupView {
    /// What the project is (its setup and settings are that kind's).
    pub kind: crate::model::Kind,
    pub prompts: Vec<PromptView>,
    pub objects: Vec<ObjectView>,
    pub settings: Settings,
    /// Setup pictures (not made for a beat), newest first.
    pub library: Vec<MediaView>,
    /// The pictures-and-video guidance used when the author hasn't written one.
    pub media_guide_default: String,
    /// What a new voice starts with: its deliveries (name, how) and the words its clips
    /// say.
    pub voice_default: Voice,
}

/// A new voice: the default deliveries and words, no clips.
pub fn default_voice(description: &str) -> Voice {
    Voice {
        description: description.into(),
        words: DEFAULT_VOICE_WORDS.into(),
        deliveries: DEFAULT_DELIVERIES
            .iter()
            .map(|(n, how)| Delivery {
                name: (*n).into(),
                how: (*how).into(),
                clip: None,
                words: String::new(),
            })
            .collect(),
    }
}

pub fn setup_view(g: &Graph, path: &[Hop]) -> SetupView {
    let target = None;
    let res = Resolver::new(g, path, target);
    let on_path: HashSet<&str> = path.iter().map(|h| h.beat.as_str()).collect();
    let applies = |a: &Anchor| a.as_ref().is_none_or(|b| on_path.contains(b.as_str()));
    let prompts = res
        .prompts()
        .into_iter()
        .map(|p| PromptView {
            id: p.id.clone(),
            rev: p.rev.clone(),
            text: p.text.clone(),
            anchor: p.anchor.clone(),
            scope: p.scope,
            history: {
                let mut h: Vec<PromptRev> = g
                    .prompts
                    .iter()
                    .filter(|x| x.id == p.id && applies(&x.anchor))
                    .cloned()
                    .collect();
                h.sort_by_key(|x| x.at);
                h
            },
        })
        .collect();
    let objects = res
        .objects()
        .into_iter()
        .map(|o| ObjectView {
            id: o.id.clone(),
            rev: o.rev.clone(),
            name: o.name.clone(),
            description: o.description.clone(),
            refs: o
                .refs
                .iter()
                .map(|r| (r.clone(), g.media.get(&r.media).map(MediaView::of)))
                .collect(),
            talks: o.talks,
            voice: o.voice.clone(),
            clips: o
                .voice
                .iter()
                .flat_map(|v| &v.deliveries)
                .map(|d| {
                    d.clip
                        .as_ref()
                        .and_then(|c| g.media.get(c))
                        .map(MediaView::of)
                })
                .collect(),
            anchor: o.anchor.clone(),
            history: {
                let mut h: Vec<ObjectRev> = g
                    .objects
                    .iter()
                    .filter(|x| x.id == o.id && applies(&x.anchor))
                    .cloned()
                    .collect();
                h.sort_by_key(|x| x.at);
                h
            },
        })
        .collect();
    // Setup pictures (voice clips are shown with their voice).
    let mut library: Vec<&Media> = g
        .media
        .values()
        .filter(|m| m.beat.is_none() && m.kind != MediaKind::Audio)
        .collect();
    library.sort_by_key(|m| std::cmp::Reverse(m.at));
    SetupView {
        kind: g.kind(),
        prompts,
        objects,
        settings: res.settings(),
        library: library.into_iter().map(MediaView::of).collect(),
        media_guide_default: DEFAULT_MEDIA_GUIDE.into(),
        voice_default: default_voice(""),
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ExportReport {
    pub beats: usize,
    pub pending_dropped: usize,
    /// Choices nobody took: disabled for players of a read-only export.
    pub untaken: Vec<(BeatId, String)>,
    /// Media not finished: left out.
    pub media_unfinished: usize,
}

pub fn export_report(g: &Graph) -> ExportReport {
    let reach = g.reachable();
    let mut r = ExportReport::default();
    for id in &reach {
        let b = &g.beats[id];
        if b.pending {
            r.pending_dropped += 1;
            continue;
        }
        r.beats += 1;
        if let Next::Choices { choices, .. } = &b.next {
            for (i, c) in choices.iter().enumerate() {
                let taken = g
                    .versions(id, i)
                    .iter()
                    .any(|v| g.beats.get(v).is_some_and(|x| !x.pending));
                if !taken {
                    r.untaken.push((id.clone(), c.label.clone()));
                }
            }
        }
    }
    r.untaken.sort();
    r.media_unfinished = g
        .media
        .values()
        .filter(|m| m.status != MediaStatus::Ready)
        .count();
    r
}

/// The plan of the scene a path ends in, as rows for the reader's notes.
fn scene_rows(g: &Graph, path: &[crate::model::Hop]) -> Vec<(String, String)> {
    // A movie's clip: what the plan says of it, its scene and the film.
    if let Some(last) = path.last()
        && g.beats.get(&last.beat).is_some_and(|b| b.clip.is_some())
        && let Some((start, plan)) =
            crate::movie::plan_for(g, &path[..path.len() - 1], Some(&last.beat))
    {
        let idx = path.len() - 1 - start;
        let clips = plan.clips();
        let mut rows = vec![];
        let mut put = |k: &str, v: &str| {
            if !v.trim().is_empty() {
                rows.push((k.to_string(), v.trim().to_string()));
            }
        };
        if let Some((si, c)) = clips.get(idx) {
            let s = &plan.scenes[*si];
            put(
                "Clip",
                &format!("{} of {}", path.len(), start + clips.len()),
            );
            if c.moments.is_empty() {
                put("Planned", &c.action);
                let lines: Vec<String> = c
                    .lines
                    .iter()
                    .map(|l| format!("{}: \"{}\"", l.who.trim(), l.words.trim()))
                    .collect();
                put("Lines", &lines.join(" "));
            } else {
                let moments: Vec<String> =
                    c.moments.iter().map(crate::movie::moment_line).collect();
                put(
                    "Planned",
                    &moments.join(
                        "
",
                    ),
                );
            }
            put("Scene", &s.title);
            put("Where", &s.place);
            put("Blocking", &s.blocking);
            put("Music", &s.music);
        }
        put("The film", &plan.story);
        put("Style", &plan.style);
        return rows;
    }
    let Some(i) = crate::model::scene_start(g, path) else {
        return vec![];
    };
    let Some(b) = g.beats.get(&path[i].beat) else {
        return vec![];
    };
    let mut rows = vec![];
    let mut put = |k: &str, v: &str| {
        if !v.trim().is_empty() {
            rows.push((k.to_string(), v.trim().to_string()));
        }
    };
    match &b.scene {
        Some(p) => {
            put("Scene", &p.title);
            put("Where", &p.place);
            put("Who", &p.who.join(", "));
            put("Point", &p.point);
            put("Ends", &p.ends);
        }
        None => put("Scene", b.label.as_deref().unwrap_or("")),
    }
    put("Beat", &(path.len() - i).to_string());
    rows
}
