//! A chat: people the author made, in a situation, and someone writing with them. The
//! scenario is the project (its cast, situation and settings); every chat started from it
//! keeps the scenario as it was then.
//!
//! A chat's turns are a tree: undoing moves its tip back and loses nothing, writing again
//! or answering differently grows another branch beside the first.
//!
//! The model writes a reply as plain text in a layout ([`parse`]): who says what, pictures
//! they send, the picture of them on screen, and what the reader might answer. It streams
//! as it's written, and whatever comes is taken as far as it can be: nothing is refused.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::backend::Message;
use crate::model::*;

/// The reader's name in the scenario, and who they are.
pub const YOU_NAME_PROMPT: &str = "you_name";
pub const YOU_PROMPT: &str = "you";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChatStyle {
    /// Writing to each other from wherever they are.
    #[default]
    Texting,
    /// In the same place: what's done counts as much as what's said.
    InPerson,
}

/// How often they send something nobody asked for. Told to the model in words: when is
/// theirs to judge.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HowOften {
    /// Only when asked.
    Asked,
    Rarely,
    #[default]
    Sometimes,
    Often,
}

fn rarely() -> HowOften {
    HowOften::Rarely
}

/// A chat scenario's own settings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ChatSettings {
    #[serde(default)]
    pub chat_style: ChatStyle,
    /// New chats show a live picture of who's there above the messages (each chat can
    /// switch it on or off).
    #[serde(default = "yes")]
    pub photo_chat: bool,
    /// What's said is spoken aloud, by those with a voice.
    #[serde(default)]
    pub chat_voices: bool,
    /// They know what time it is and how long it's been (off: time stands still while the
    /// reader is away).
    #[serde(default)]
    pub real_time: bool,
    /// They write first when a chat starts.
    #[serde(default = "yes")]
    pub they_start: bool,
    /// How long a video someone sends runs (seconds).
    #[serde(default = "default_video_secs")]
    pub chat_video_secs: f32,
    /// How often they send pictures, and videos, without being asked.
    #[serde(default)]
    pub chat_pictures: HowOften,
    #[serde(default = "rarely")]
    pub chat_videos: HowOften,
}

fn yes() -> bool {
    true
}

fn default_video_secs() -> f32 {
    5.0
}

impl Default for ChatSettings {
    fn default() -> Self {
        Self {
            chat_style: ChatStyle::default(),
            photo_chat: true,
            chat_voices: false,
            real_time: false,
            they_start: true,
            chat_video_secs: default_video_secs(),
            chat_pictures: HowOften::default(),
            chat_videos: rarely(),
        }
    }
}

/// The scenario as it was when a chat started.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Scenario {
    pub settings: Settings,
    pub prompts: Vec<PromptRev>,
    pub cast: Vec<ObjectRev>,
}

impl Scenario {
    pub fn of(g: &Graph) -> Self {
        let res = Resolver::new(g, &[], None);
        Self {
            settings: res.settings(),
            prompts: res.prompts().into_iter().cloned().collect(),
            cast: res.objects().into_iter().cloned().collect(),
        }
    }

    pub fn prompt(&self, id: &str) -> &str {
        self.prompts
            .iter()
            .find(|p| p.id == id)
            .map_or("", |p| p.text.trim())
    }

    /// What the cast calls the reader.
    pub fn you(&self) -> &str {
        match self.prompt(YOU_NAME_PROMPT) {
            "" => "You",
            n => n,
        }
    }
}

/// A chat, as it was started (never changes).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ChatStart {
    pub id: String,
    pub at: u64,
    pub scenario: Box<Scenario>,
}

/// What a chat is waiting to have written.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Owed {
    /// What the others say next.
    Reply,
    /// How things look at this moment, alone: the live picture, or (`ChatState::want`) a
    /// picture or video of its own.
    Look,
}

/// Something told to one of the cast alone.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PrivateNote {
    pub id: String,
    /// Whose (their object id).
    pub who: String,
    pub text: String,
    pub at: u64,
}

/// Where a chat stands.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ChatState {
    pub id: String,
    pub name: String,
    /// The last turn on screen (none: nothing written yet).
    #[serde(default)]
    pub tip: Option<String>,
    /// Tips undone, the latest last.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub redo: Vec<String>,
    #[serde(default)]
    pub live: bool,
    #[serde(default)]
    pub owed: Option<Owed>,
    /// Counts what was asked for: a reply to an earlier ask never lands.
    #[serde(default)]
    pub ask: u64,
    /// The reader asks for a picture or video with what they sent.
    #[serde(default)]
    pub want: Option<MediaKind>,
    /// Media the reader is waiting on (not put in the background).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub front: Vec<MediaId>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<PrivateNote>,
    pub at: u64,
}

/// What the reader sent.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Sent {
    /// What they do (in person).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub action: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    /// Their date and time, in words.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub when: String,
}

/// One message in a reply.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Say {
    /// Who from (none: something happening around them).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub who: Option<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    /// A picture or video they send.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media: Option<MediaId>,
    /// It, spoken.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice: Option<MediaId>,
    /// A picture or video nobody asked for.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unasked: bool,
}

/// A live picture with another expression or gesture, made ahead to be put up at once.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Look {
    pub name: String,
    pub media: MediaId,
}

/// Someone comes into a chat or leaves it (the reader's doing).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum ChatEvent {
    Joins { who: Box<ObjectRev> },
    Leaves { who: String, name: String },
}

/// A picture or video on its way in a reply.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Sends {
    /// (Nobody: the live picture changes.)
    pub who: String,
    pub kind: MediaKind,
    /// The reader asked for it, and may wait on it.
    pub asked: bool,
    /// The live picture, somewhere else than the one before.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub elsewhere: bool,
}

/// One turn: what the reader sent, or what came back, or someone joining or leaving.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ChatTurn {
    pub id: String,
    pub chat: String,
    #[serde(default)]
    pub parent: Option<String>,
    pub at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sent: Option<Sent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event: Option<ChatEvent>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub says: Vec<Say>,
    /// A new live picture.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live: Option<MediaId>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub looks: Vec<Look>,
    /// A look made earlier, put up with this.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub show: Option<MediaId>,
    /// What the reader might answer.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub suggest: Vec<Sent>,
    /// The reader cut in here.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cut: bool,
    /// Said to be sent, not yet put in words (then it's one of `says`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sends: Option<Sends>,
    /// The reply as the model wrote it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub raw: String,
    /// What it says people have on ([`WEARS`]): only those it says it of.
    #[serde(default, skip_serializing_if = "Sheet::is_empty")]
    pub now: Sheet,
}

/// The entry in [`ChatTurn::now`] for a place, under its name.
pub const PLACE: &str = "what it looks like";
/// The entry in [`ChatTurn::now`] for clothes.
pub const WEARS: &str = "wearing";

/// What everyone has on after `path`, as far as it was said.
pub fn looks_now(path: &[&ChatTurn]) -> Sheet {
    let mut all = Sheet::new();
    for t in path {
        write_on(&mut all, &t.now);
    }
    all
}

/// Said again to the writer once the part that said it is put away.
fn seen_words(s: &Sheet) -> String {
    let each: Vec<String> = s
        .iter()
        .map(|(who, a)| {
            let a: Vec<String> = a
                .iter()
                .filter(|(_, v)| !v.trim().is_empty())
                .map(|(k, v)| format!("{k}: {}", v.trim()))
                .collect();
            format!("{who}: {}.", a.join("; "))
        })
        .collect();
    format!(
        "(As seen by now, till something changes it. {})",
        each.join(" ")
    )
}

impl ChatTurn {
    /// Written by the model.
    pub fn theirs(&self) -> bool {
        self.sent.is_none() && self.event.is_none()
    }

    /// Everything made for it.
    pub fn media(&self) -> impl Iterator<Item = &MediaId> {
        self.says
            .iter()
            .flat_map(|s| s.media.iter().chain(&s.voice))
            .chain(self.live_alone())
            .chain(self.looks.iter().map(|l| &l.media))
    }

    /// The live picture made for it, unless it's one somebody sent.
    pub fn live_alone(&self) -> Option<&MediaId> {
        self.live
            .as_ref()
            .filter(|id| !self.says.iter().any(|s| s.media.as_ref() == Some(*id)))
    }
}

/// What's remembered of a chat up to a turn, written down when it grew long.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ChatMemory {
    pub chat: String,
    pub turn: String,
    pub text: String,
}

/// Every chat of a scenario.
#[derive(Clone, Default, Debug)]
pub struct Chats {
    pub starts: HashMap<String, ChatStart>,
    pub states: HashMap<String, ChatState>,
    pub turns: HashMap<String, ChatTurn>,
    /// By turn.
    pub memories: HashMap<String, ChatMemory>,
    /// Turns after each turn, oldest first (`""`-prefixed chat id: the first ones).
    pub after: HashMap<String, Vec<String>>,
}

fn root_key(chat: &str) -> String {
    format!("chat:{chat}")
}

impl Chats {
    pub fn add_turn(&mut self, t: ChatTurn) {
        let from = t.parent.clone().unwrap_or_else(|| root_key(&t.chat));
        let v = self.after.entry(from).or_default();
        if !v.contains(&t.id) {
            v.push(t.id.clone());
        }
        self.turns.insert(t.id.clone(), t);
    }

    pub fn forget(&mut self, chat: &str) {
        self.starts.remove(chat);
        self.states.remove(chat);
        let turns = &self.turns;
        self.after
            .retain(|k, _| k != &root_key(chat) && turns.get(k).is_none_or(|t| t.chat != chat));
        self.memories.retain(|_, m| m.chat != chat);
        self.turns.retain(|_, t| t.chat != chat);
    }

    /// The turns from the first to `tip`.
    pub fn path(&self, tip: Option<&str>) -> Vec<&ChatTurn> {
        let mut v = Vec::new();
        let mut at = tip.and_then(|t| self.turns.get(t));
        while let Some(t) = at {
            v.push(t);
            at = t.parent.as_ref().and_then(|p| self.turns.get(p));
        }
        v.reverse();
        v
    }

    /// The turns on a chat's screen.
    pub fn on(&self, chat: &str) -> Vec<&ChatTurn> {
        self.path(self.states.get(chat).and_then(|s| s.tip.as_deref()))
    }

    /// `turn` and the ones beside it (other answers, other words), oldest first.
    pub fn beside(&self, turn: &ChatTurn) -> &[String] {
        let from = turn.parent.clone().unwrap_or_else(|| root_key(&turn.chat));
        self.after.get(&from).map_or(&[], Vec::as_slice)
    }

    /// The end of the newest line of turns from `turn` on.
    pub fn end_of(&self, turn: &str) -> String {
        let mut at = turn.to_string();
        while let Some(n) = self.after.get(&at).and_then(|v| v.last()) {
            at = n.clone();
        }
        at
    }

    /// Who's in the chat along `path`.
    pub fn cast(&self, chat: &str, path: &[&ChatTurn]) -> Vec<ObjectRev> {
        let mut cast = self
            .starts
            .get(chat)
            .map(|c| c.scenario.cast.clone())
            .unwrap_or_default();
        for t in path {
            match &t.event {
                Some(ChatEvent::Joins { who }) => {
                    cast.retain(|o| o.id != who.id);
                    cast.push((**who).clone());
                }
                Some(ChatEvent::Leaves { who, .. }) => cast.retain(|o| &o.id != who),
                None => {}
            }
        }
        cast
    }

    /// Everyone who has been in the chat along `path` (those who left keep their name and
    /// face on what they wrote).
    pub fn everyone(&self, chat: &str, path: &[&ChatTurn]) -> Vec<ObjectRev> {
        let mut all = self
            .starts
            .get(chat)
            .map(|c| c.scenario.cast.clone())
            .unwrap_or_default();
        for t in path {
            if let Some(ChatEvent::Joins { who }) = &t.event {
                all.retain(|o| o.id != who.id);
                all.push((**who).clone());
            }
        }
        all
    }
}

/// The one picture or video on show: whatever was finished last (a look: put up last).
pub fn current(g: &Graph, path: &[&ChatTurn]) -> Option<MediaId> {
    let made = |id: &MediaId| {
        g.media
            .get(id)
            .filter(|m| m.status == MediaStatus::Ready)
            .map(|m| m.made.at.unwrap_or(m.at))
    };
    let mut all: Vec<(u64, &MediaId)> = Vec::new();
    for t in path {
        for id in t
            .says
            .iter()
            .filter_map(|s| s.media.as_ref())
            .chain(t.live_alone())
        {
            all.extend(made(id).map(|at| (at, id)));
        }
        if let Some(id) = &t.show {
            all.extend(made(id).map(|_| (t.at, id)));
        }
    }
    all.into_iter()
        .max_by_key(|(at, _)| *at)
        .map(|(_, id)| id.clone())
}

/// The picture the next live one goes on from: the newest live one made, or a look put up
/// since. (Not one somebody sent, though it was on show: it can be of anything.)
pub fn live_now(g: &Graph, path: &[&ChatTurn]) -> Option<MediaId> {
    let ready = |id: &MediaId| {
        g.media
            .get(id)
            .is_some_and(|m| m.status == MediaStatus::Ready)
    };
    path.iter().rev().find_map(|t| {
        t.show
            .iter()
            .chain(t.live_alone())
            .find(|m| ready(m))
            .map(|m| m.to_string())
    })
}

/// The turn whose live picture is the newest asked for.
pub fn live_turn<'a>(path: &[&'a ChatTurn]) -> Option<&'a ChatTurn> {
    path.iter().rev().find(|t| t.live.is_some()).copied()
}

// What the model reads.

/// What a chat's reply is made from.
pub struct Ask<'a> {
    pub scenario: &'a Scenario,
    pub cast: &'a [ObjectRev],
    pub path: &'a [&'a ChatTurn],
    pub memory: Option<&'a ChatMemory>,
    pub state: &'a ChatState,
    pub owed: Owed,
    /// Looks made and ready to put up.
    pub looks: Vec<String>,
    /// A picture, a video, may come by itself this time.
    pub may: (bool, bool),
}

/// How a picture or video is put in words. Said only where one is to be written: standing
/// in the instructions, one came with every reply (2026-12-26, real runs).
fn described(s: &Scenario, one: &str) -> String {
    let you = s.you();
    format!(
        "It's painted or filmed from those words alone, by someone who has read nothing of this and makes up whatever they don't say: so write all of it out, in one long paragraph of 200 words or more, plain and exact. First one sentence with what it shows. Then the framing and angle, and where everyone is in it. Who is in it, by name, and how much of them is seen; how they sit, stand or lie, what each hand does, their expression, where they look; how what they have on is worn just then (open, wet, slipped off a shoulder) and what they hold. The place and everything in it that shows, with materials and colours; the light, where it comes from and its colour; the time of day, the weather, the mood. For a video, then what happens second by second over its {} seconds, how the camera moves, what is heard, and any words spoken, in quotes. Their face, hair and build are known: leave those out unless something changed them. {you} is the one looking: never in it, never named there, at most their own hands or body as they see it themselves.\nA line of its own before it, starting with [Wears: {one}], says everything {one} has on, each piece with its colour, cut and material. It comes before the first picture or video of them, and again only when it changes; it goes with every picture of them till then, so nobody's clothes change by themselves. A line starting with [Place: the kitchen] does the same for a place, before it's first seen: its walls, furniture, things and where they are, its light. Whatever is seen there later is that same place.\n",
        s.settings.chat.chat_video_secs.round() as u32,
    )
}

/// The standing instructions of a chat: the same for the whole of it, so what the backend
/// has read stays read. Who joins or leaves later is said where it happens.
pub fn system(s: &Scenario, live: bool) -> String {
    use std::fmt::Write;
    let you = s.you();
    let here = s.settings.chat.chat_style == ChatStyle::InPerson;
    let mut o = String::new();
    let _ = writeln!(
        o,
        "You write everyone in this {} except {you}. {you} is a real person, writing back as it goes: never write {you}'s words, acts, thoughts or feelings.",
        if here { "scene" } else { "chat" }
    );
    let story = s.prompt(STORY_PROMPT);
    if !story.is_empty() {
        let _ = write!(o, "\nTHE SITUATION\n{story}\n");
    }
    let _ = write!(o, "\n{}\n", you.to_uppercase());
    match s.prompt(YOU_PROMPT) {
        "" => o.push_str("(Nothing more is known about them yet.)\n"),
        t => {
            let _ = writeln!(o, "{t}");
        }
    }
    o.push_str("\nTHE OTHERS\n");
    for c in &s.cast {
        let _ = writeln!(o, "- {}: {}", c.name.trim(), c.description.trim());
    }
    let _ = write!(
        o,
        "\nHOW THEY ARE\nEach is their own person. How they talk, what they want, what they'll go along with and what they won't come from who they are and from what has happened here: they can agree, refuse, tease, dodge, change their mind. {you} leads: go where {you} takes it. There's no plot to get to and nothing to wrap up.\n"
    );
    o.push_str(if s.cast.len() > 1 {
        "Only those with something to say answer; the rest stay quiet. They talk to each other too, not only to the one who wrote.\n"
    } else {
        ""
    });
    if here {
        let _ = writeln!(
            o,
            "Everyone is in the same place as {you}. What someone does goes between asterisks in the same message as what they say: *leans on the counter* You're early. What {you} does comes the same way: take it as done, and have them react to it."
        );
    } else {
        o.push_str("They're writing on their phones, apart: messages as people really type them, mostly short, several in a row when that's how it comes. Nobody sees anybody except in what's sent.\n");
    }
    if s.settings.chat.chat_voices {
        let mut ways: Vec<&str> = Vec::new();
        for d in s
            .cast
            .iter()
            .filter(|c| c.talks)
            .flat_map(|c| c.voice.iter().flat_map(|v| &v.deliveries))
        {
            let n = d.name.trim();
            if !n.is_empty() && !ways.contains(&n) {
                ways.push(n);
            }
        }
        if ways.len() > 1 {
            let _ = writeln!(
                o,
                "What they say is spoken aloud. How it's said can go with the sender, [Name, {}], one of: {}.",
                ways[1],
                ways.join(", ")
            );
        }
    }
    let mut more: Vec<&PromptRev> = s
        .prompts
        .iter()
        .filter(|p| {
            ![
                STORY_PROMPT,
                STYLE_PROMPT,
                MEDIA_PROMPT,
                YOU_PROMPT,
                YOU_NAME_PROMPT,
            ]
            .contains(&p.id.as_str())
                && !p.text.trim().is_empty()
        })
        .collect();
    more.sort_by_key(|p| p.at);
    for p in more {
        let _ = writeln!(o, "{}", p.text.trim());
    }
    // (In prose: a layout shown with blanks in it came back blanks and all.)
    let one = s.cast.first().map_or("Name", |c| c.name.trim());
    let _ = writeln!(
        o,
        "\nTHE LAYOUT\nEvery message starts on a new line with its sender's name in square brackets, like [{one}], and goes on as plain text: {}. One person can send several, and a message can be a single word.",
        if here {
            "what they do and say"
        } else {
            "just what they typed"
        }
    );
    if here {
        o.push_str("Most replies are only people. When something happens by itself that they'd have to deal with (the lights go out, someone knocks), it goes under [Around you]; weather, sounds and mood that change nothing are left out.\n");
    }
    let _ = writeln!(
        o,
        "Last come three lines that each start with [Reply]: what {you} could {} next, in {you}'s own words, ready to send as they are, each taking it another way.",
        if here { "say or do" } else { "write" }
    );
    let _ = writeln!(
        o,
        "\nWhen {you} asks for a picture or a video, whoever is willing says so in their messages, and after those comes a line that is only [{one} sends: picture] or [{one} sends: video]. What it shows is asked for afterwards."
    );
    if live {
        let _ = writeln!(
            o,
            "\nTHE LIVE PICTURE\nAbove the messages {you} sees one picture of {}. It stays up while people talk, often for many messages. When the scene itself looks different (another place, someone come or gone, people doing something else altogether), a line that is only [Picture now] comes after the messages; somewhere else than before, [Picture now, new place]. What it shows is asked for afterwards.",
            if here {
                "what's before their eyes"
            } else {
                "who they're talking with, as if on a call"
            }
        );
    }
    o
}

/// "*reaches out* Come with me."
fn sent_text(s: &Sent) -> String {
    match (s.action.trim(), s.text.trim()) {
        ("", t) => t.to_string(),
        (a, "") => format!("*{a}*"),
        (a, t) => format!("*{a}* {t}"),
    }
}

fn gap_words(ms: u64) -> Option<String> {
    let min = ms / 60_000;
    let many = |n: u64, w: &str| format!("{n} {w}{}", if n == 1 { "" } else { "s" });
    match min {
        0..=29 => None,
        30..=119 => Some(many(min, "minute")),
        120..=2879 => Some(many(min / 60, "hour")),
        _ => Some(many(min / 1440, "day")),
    }
}

/// A turn as the model reads it.
fn turn_text(s: &Scenario, t: &ChatTurn, before: Option<&ChatTurn>) -> (&'static str, String) {
    if let Some(e) = &t.event {
        return (
            "user",
            match e {
                ChatEvent::Joins { who } => format!(
                    "({} joins. {}: {})",
                    who.name.trim(),
                    who.name.trim(),
                    who.description.trim()
                ),
                ChatEvent::Leaves { name, .. } => format!("({name} leaves.)"),
            },
        );
    }
    let Some(sent) = &t.sent else {
        return ("assistant", t.raw.trim().to_string());
    };
    let mut o = String::new();
    if before.is_some_and(|b| b.cut) {
        o.push_str(&format!("({} cuts in there.)\n", s.you()));
    }
    if s.settings.chat.real_time && !sent.when.trim().is_empty() {
        let gap = before.and_then(|b| gap_words(t.at.saturating_sub(b.at)));
        o.push_str(&match gap {
            Some(g) => format!("({}, {g} later.)\n", sent.when.trim()),
            None => format!("({}.)\n", sent.when.trim()),
        });
    }
    o.push_str(&format!("[{}] {}", s.you(), sent_text(sent)));
    ("user", o)
}

/// How much of a chat the model reads word for word (characters) before what came
/// earlier is written down and put away; about 6000 tokens, some 50 s of reading when
/// it has to be read from the start.
pub const LONG: usize = 24_000;

/// How much of it, at the end, stays word for word beside what was written down.
const KEPT: usize = LONG / 4;

/// Where the part read word for word begins, and what's remembered from before it.
pub fn segment<'a>(chats: &'a Chats, path: &[&ChatTurn]) -> (usize, Option<&'a ChatMemory>) {
    let Some((i, m)) = path
        .iter()
        .enumerate()
        .rev()
        .find_map(|(i, t)| chats.memories.get(&t.id).map(|m| (i, m)))
    else {
        return (0, None);
    };
    let mut from = i + 1;
    let mut chars = 0;
    while from > 0 {
        chars += weight(path[from - 1]);
        if chars > KEPT {
            break;
        }
        from -= 1;
    }
    (from, Some(m))
}

fn weight(t: &ChatTurn) -> usize {
    t.raw.len()
        + t.sent
            .as_ref()
            .map_or(0, |s| s.text.len() + s.action.len() + 20)
}

/// How long the part since the last memory has grown.
pub fn grown(chats: &Chats, path: &[&ChatTurn]) -> usize {
    let from = path
        .iter()
        .rposition(|t| chats.memories.contains_key(&t.id))
        .map_or(0, |i| i + 1);
    path[from..].iter().map(|t| weight(t)).sum()
}

fn push(v: &mut Vec<Message>, role: &str, text: String) {
    match v.last_mut() {
        Some(m) if m.role == role => {
            m.content.push('\n');
            m.content.push_str(&text);
        }
        _ => v.push(Message::new(role, text)),
    }
}

/// Turns before a chat gets a name from what goes on in it.
const NAMED_AFTER: usize = 3;

/// The name a chat has till it gets a better one: the `n`th of its scenario.
pub fn plain_name(n: usize) -> String {
    format!("Chat {n}")
}

/// Still has the name it got when it was started without one.
pub fn unnamed(name: &str) -> bool {
    name.strip_prefix("Chat ")
        .is_some_and(|n| n.parse::<usize>().is_ok_and(|n| plain_name(n) == name))
}

/// What the model is asked at the end of a chat: said last, where it's heeded.
fn tail(a: &Ask) -> String {
    use std::fmt::Write;
    let you = a.scenario.you();
    let mut o = String::new();
    for n in &a.state.notes {
        if let Some(c) = a.cast.iter().find(|c| c.id == n.who) {
            let _ = writeln!(
                o,
                "(For {} alone, from now on: {} Nobody else knows, and it's never said that they were told.)",
                c.name.trim(),
                ended(&n.text)
            );
        }
    }
    let live_yet = a.path.iter().any(|t| t.live.is_some());
    // Before anything is painted of them, what they have on.
    let on = looks_now(a.path);
    let bare: Vec<String> = a
        .cast
        .iter()
        .filter(|c| !on.keys().any(|k| same_name(k, &c.name)))
        .map(|c| format!("[Wears: {}]", c.name.trim()))
        .collect();
    if !bare.is_empty() && a.owed == Owed::Look {
        let _ = writeln!(
            o,
            "(Not said yet, so right before a picture or video, each on a line of its own: {}.)",
            bare.join(", ")
        );
    }
    let one = a.cast.first().map_or("Name", |c| c.name.trim());
    if a.owed == Owed::Look {
        o.push_str(&described(a.scenario, one));
    }
    if a.owed == Owed::Look
        && let Some(kind) = a.state.want
    {
        let what = if kind == MediaKind::Video {
            "video"
        } else {
            "picture"
        };
        if let Some(Sends { who, .. }) = a.path.last().and_then(|t| t.sends.as_ref()) {
            let _ = write!(
                o,
                "(Now the {what} {who} sends, just as the last messages have it, and nothing else: [{who}: {what}] and all of it in words.)"
            );
            return o;
        }
    }
    if a.owed == Owed::Look && a.state.want == Some(MediaKind::Video) {
        o.push_str("(Nobody writes anything now. Give only a video of this moment: the last message come to life, what is done and said in it, by those in it, where they are. One line, [Video now] and what moves in it from start to end, all of it in words.)");
        return o;
    }
    if a.owed == Owed::Look {
        o.push_str("(Nobody writes anything now. Give only the live picture of this moment: the last message made into a picture, what is done in it, by those in it, where they are. One line, [Picture now] and all of it in words. Under it there can be up to three lines like [Look: laughing], one word for another expression or gesture in that same moment, going on with only what's different.)");
        return o;
    }
    // (Only that they send it: with how to describe one said here, right after what the
    // reader wrote, they answered that instead of the reader; 2026-12-26.)
    let named = |k: MediaKind| {
        if k == MediaKind::Video {
            "video"
        } else {
            "picture"
        }
    };
    if let Some(k) = a.state.want {
        let k = named(k);
        let _ = writeln!(
            o,
            "({you} asks for a {k} here. Whoever is willing sends it: after the messages, a line that is only [{one} sends: {k}]. They can also say no.)"
        );
    } else if a.may.0 || a.may.1 {
        let k = named(if a.may.1 {
            MediaKind::Video
        } else {
            MediaKind::Image
        });
        let _ = writeln!(
            o,
            "(This time somebody may send a {k} without being asked, if there's something to show: after the messages, a line that is only [{one} sends: {k}].)"
        );
    }
    if a.state.live && !a.looks.is_empty() {
        let _ = writeln!(
            o,
            "(Ready to put up at once with [Show: ...]: {}.)",
            a.looks.join(", ")
        );
    }
    let names: Vec<&str> = a.cast.iter().map(|c| c.name.trim()).collect();
    let _ = write!(
        o,
        "({}Next: what comes from {}, each message under its [name]{}{}; then three [Reply] lines, {you}'s own words, ready to send.)",
        if a.path.iter().any(|t| t.theirs()) {
            ""
        } else {
            "This is where it starts. "
        },
        match names.as_slice() {
            [] => "the others".to_string(),
            [one] => one.to_string(),
            [most @ .., last] => format!("{} or {last}", most.join(", ")),
        },
        if names.len() > 1 {
            ", from whoever has something to say (often that's one of them)"
        } else {
            ""
        },
        match (a.state.live, live_yet) {
            (false, _) => "",
            (true, false) => "; then [Picture now], the first one",
            // Named here, it came with every reply.
            (true, true) => "",
        },
    );
    if unnamed(&a.state.name) && a.path.len() >= NAMED_AFTER {
        o.push_str("\n(This once, one more line after those, starting with [Title] as they start with [Reply]: a name for this chat, two to five words, from what's going on in it.)");
    }
    o
}

/// Replies without one before the next may come by itself, for [`HowOften::Sometimes`].
const NOW_AND_THEN: usize = 5;

/// Whether a picture (or video) nobody asked for may come now, by how often the author
/// wants them. Only then is the model told it may send one: told in its standing
/// instructions, however sparingly, it sent one with every reply (2026-12-26, real runs).
/// Often: not twice in a row. Sometimes: a few replies apart. Rarely: only when something
/// has just changed (another place, someone coming or going, a while later).
pub fn may_send(s: &Settings, path: &[&ChatTurn], g: &Graph, kind: MediaKind) -> bool {
    let came = |t: &ChatTurn| {
        (t.says.iter().filter_map(|x| x.media.as_ref()))
            .any(|m| g.media.get(m).is_none_or(|m| m.kind == kind))
    };
    let since = path
        .iter()
        .rev()
        .filter(|t| t.theirs())
        .take_while(|t| !came(t))
        .filter(|t| t.says.iter().any(|x| !x.text.is_empty()))
        .count();
    match match kind {
        MediaKind::Video => s.chat.chat_videos,
        _ => s.chat.chat_pictures,
    } {
        HowOften::Asked => false,
        HowOften::Often => since > 0,
        HowOften::Sometimes => since >= NOW_AND_THEN,
        HowOften::Rarely => {
            // Since their last reply, or in it.
            let last = path.iter().rposition(|t| t.theirs());
            last.is_some_and(|l| {
                since > 0
                    && (path[l].raw.to_lowercase().contains("new place]")
                        || (l + 1..path.len()).any(|i| {
                            path[i].event.is_some()
                                || gap_words(path[i].at.saturating_sub(path[i - 1].at)).is_some()
                        }))
            })
        }
    }
}

/// How a changed live picture is told when it's read again.
pub const ON_SCREEN: &str = "The picture on screen now";

/// A reply as it's read again: without the pictures and videos sent in it, and those told
/// apart from it (a model that reads itself sending videos sends more).
pub fn without_sent(raw: &str) -> (String, Vec<String>) {
    let (mut words, mut sent) = (Vec::new(), Vec::<String>::new());
    let mut in_sent = false;
    for l in raw.trim().lines() {
        let head = l
            .trim_start()
            .trim_start_matches("**")
            .strip_prefix('[')
            .and_then(|x| x.split_once(']'));
        if let Some((inner, text)) = head {
            let low = inner.to_lowercase();
            let (who, what) = inner.split_once(':').unwrap_or((inner, ""));
            let what = what.to_lowercase();
            let is = |w: &[&str]| w.iter().any(|x| what.contains(x));
            // The live picture: that it changed, and to what.
            if low.starts_with("picture now") || low.starts_with("look:") {
                let text = text.trim_start_matches([':', '*', ' ']).trim();
                in_sent = low.starts_with("picture now") && !text.is_empty();
                if in_sent {
                    sent.push(format!("{ON_SCREEN}: {text}"));
                }
                continue;
            }
            let kind = if low.starts_with("video now") || is(&["video", "clip"]) {
                "a video"
            } else if is(&["picture", "photo", "image", "selfie"]) {
                "a picture"
            } else {
                ""
            };
            // (Only that it was coming.)
            if who.trim().to_lowercase().ends_with(" sends") {
                in_sent = false;
                continue;
            }
            in_sent = !kind.is_empty() && !low.starts_with("reply") && !low.starts_with("look");
            if in_sent {
                let text = text.trim_start_matches([':', '*', ' ']).trim();
                sent.push(if low.starts_with("video now") {
                    format!("{kind} of that moment: {text}")
                } else {
                    format!("{} sent {kind}: {text}", who.trim())
                });
                continue;
            }
        } else if in_sent {
            if let Some(x) = sent.last_mut().filter(|_| !l.trim().is_empty()) {
                x.push(' ');
                x.push_str(l.trim());
            }
            continue;
        }
        words.push(l);
    }
    // Only what each showed: with all its words to read, the next came out the same.
    for x in &mut sent {
        if let Some(i) = x.find(". ") {
            x.truncate(i + 1);
        }
    }
    (words.join("\n").trim().to_string(), sent)
}

fn ended(t: &str) -> String {
    let t = t.trim();
    if t.ends_with(['.', '!', '?']) {
        t.to_string()
    } else {
        format!("{t}.")
    }
}

/// What somebody sends as the model put it in words, each part where it belongs: clothes
/// and places on lines of their own, then the picture, whatever heads it had or hadn't.
/// (Run together, how somebody sat was kept as part of the room; 2026-12-26.)
pub fn tidy_sent(raw: &str, x: &Sends) -> String {
    let (mut kept, mut words, mut looks) = (Vec::new(), Vec::new(), Vec::new());
    'lines: for l in raw.lines() {
        let mut l = l.trim();
        let keep = loop {
            let head = l.trim_start_matches("**").strip_prefix('[');
            let Some((inner, after)) = head.and_then(|x| x.split_once(']')) else {
                break false;
            };
            let low = inner.to_lowercase();
            if low.starts_with("wears") || low.starts_with("place") {
                break true;
            }
            if low.starts_with("look:") && x.who.is_empty() {
                looks.push(l);
                l = "";
                break false;
            }
            // Written on past it: the next message, answers. Not in the picture.
            let own = ["picture", "video", "photo", "image", "clip"];
            if !words.is_empty() && !own.iter().any(|w| low.contains(w)) {
                break 'lines;
            }
            l = after.trim_start_matches([':', '*', ' ']);
        };
        if keep {
            kept.push(l);
        } else if !l.is_empty() {
            words.push(l);
        }
    }
    let head = match x.kind {
        MediaKind::Video if x.who.is_empty() => "Video now".into(),
        _ if x.who.is_empty() && x.elsewhere => "Picture now, new place".into(),
        _ if x.who.is_empty() => "Picture now".into(),
        MediaKind::Video => format!("{}: video", x.who),
        _ => format!("{}: picture", x.who),
    };
    let what = format!("[{head}] {}", words.join(" "));
    kept.push(&what);
    kept.extend(looks);
    kept.join("\n")
}

/// As far as whole sentences go: a picture whose words were cut in on is made from those.
fn to_sentence(t: &str) -> String {
    t.rfind(['.', '!', '?'])
        .map(|i| t[..=i].to_string())
        .unwrap_or_default()
}

/// A picture's words with the reader's name out of them: a name alone would be painted as
/// one more person.
pub fn unnamed_viewer(words: &str, you: &str) -> String {
    if you.trim().is_empty() {
        return words.into();
    }
    let edge = |c: Option<char>| c.is_none_or(|c| !c.is_alphanumeric());
    let mut out = String::new();
    let mut rest = words;
    while let Some(i) = rest.find(you) {
        let after = &rest[i + you.len()..];
        let whole =
            edge(rest[..i].chars().last().or(out.chars().last())) && edge(after.chars().next());
        out.push_str(&rest[..i]);
        out.push_str(if whole { "the viewer" } else { you });
        rest = after;
    }
    out.push_str(rest);
    out
}

/// The conversation from `path[from]` on, ending in what's asked. `fresh`: from the start
/// (the system prompt, and what's remembered); else going on after a reply the backend
/// still has.
pub fn messages(a: &Ask, from: usize, fresh: bool) -> Vec<Message> {
    let mut v = Vec::new();
    if fresh {
        v.push(Message::new("system", system(a.scenario, a.state.live)));
        if let Some(m) = a.memory {
            push(
                &mut v,
                "user",
                format!(
                    "(What happened before this, as remembered:\n{})",
                    m.text.trim()
                ),
            );
            // Who came and went before the part read word for word.
            let start: Vec<&str> = a.scenario.cast.iter().map(|c| c.id.as_str()).collect();
            for c in a.cast.iter().filter(|c| !start.contains(&c.id.as_str())) {
                push(
                    &mut v,
                    "user",
                    format!(
                        "(Also here now: {}: {})",
                        c.name.trim(),
                        c.description.trim()
                    ),
                );
            }
            for c in a
                .scenario
                .cast
                .iter()
                .filter(|c| !a.cast.iter().any(|x| x.id == c.id))
            {
                push(
                    &mut v,
                    "user",
                    format!("({} isn't here any more.)", c.name.trim()),
                );
            }
        }
    }
    if fresh {
        let on = looks_now(&a.path[..from]);
        if !on.is_empty() {
            push(&mut v, "user", seen_words(&on));
        }
    }
    // What the last one read sent was put in words after it was read.
    if let Some(t) = from.checked_sub(1).filter(|_| !fresh).map(|i| a.path[i]) {
        for x in without_sent(&t.raw).1 {
            push(&mut v, "user", format!("({x})"));
        }
    }
    for i in from..a.path.len() {
        let before = i.checked_sub(1).map(|j| a.path[j]);
        let (role, text) = turn_text(a.scenario, a.path[i], before);
        // A conversation goes on from someone writing, never from a second reply in a row.
        if role == "assistant" && v.last().is_none_or(|m| m.role != "user") {
            push(&mut v, "user", "(Go on.)".into());
        }
        if role == "assistant" {
            let (words, sent) = without_sent(&text);
            if !words.is_empty() {
                push(&mut v, role, words);
            }
            for x in sent {
                push(&mut v, "user", format!("({x})"));
            }
        } else {
            push(&mut v, role, text);
        }
    }
    push(&mut v, "user", tail(a));
    v
}

/// Asks for what's to be remembered of a chat (at the end of its conversation).
pub const REMEMBER: &str = "(Stop the chat here for a moment; nobody writes. Write down what must not be forgotten, for whoever carries it on without having read it. In plain sentences, no layout, at most 400 words: what happened, in order; where everyone is now and what they wear; what was promised, asked or left open; for each of them, what they know and feel about the others by now, and any secret and who knows it.)";

// What the model writes.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaidKind {
    Words,
    Picture,
    Video,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Said {
    /// None: something happening around them.
    pub who: Option<String>,
    pub kind: SaidKind,
    pub text: String,
    /// How it's said (one of their voice's deliveries).
    pub tone: Option<String>,
}

/// A reply, read.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Reply {
    pub says: Vec<Said>,
    /// The next live picture in words, and whether it's somewhere else.
    pub live: Option<(String, bool)>,
    pub looks: Vec<(String, String)>,
    /// Who has what on.
    pub wears: Vec<(String, String)>,
    /// What a place looks like.
    pub places: Vec<(String, String)>,
    pub show: Option<String>,
    /// Who sends something the reader asked for, and what: put in words afterwards.
    pub sends: Option<(String, MediaKind)>,
    pub suggest: Vec<Sent>,
    /// A name for the chat.
    pub title: Option<String>,
}

enum Head {
    Said(Option<String>, SaidKind, Option<String>),
    Live(bool),
    Look(String),
    Show(String),
    Wears(String),
    Place(String),
    Sends(String, MediaKind),
    Suggest,
    Title,
    /// The reader's own words, written for them: left out.
    Drop,
}

/// Whose name this is: all of it, or part of it ("Elena" for "Elena Reyes").
fn named(names: &[String], said: &str) -> Option<String> {
    let n = name_words(said);
    if n.is_empty() {
        return None;
    }
    names
        .iter()
        .find(|x| name_words(x) == n)
        .or_else(|| {
            names.iter().find(|x| {
                let k = name_words(x);
                !k.is_empty() && n.iter().all(|w| k.contains(w))
            })
        })
        .cloned()
}

fn head(inner: &str, names: &[String], you: &str) -> Option<Head> {
    let inner = inner.trim();
    let low = inner.to_lowercase();
    let (a, rest) = match inner.split_once([':', ',']) {
        Some((a, r)) => (a.trim(), r.trim()),
        None => (inner, ""),
    };
    let first = a.to_lowercase();
    if let Some(who) = first.strip_suffix(" sends").and_then(|w| named(names, w)) {
        let video = rest.to_lowercase().contains("video");
        return Some(Head::Sends(
            who,
            if video {
                MediaKind::Video
            } else {
                MediaKind::Image
            },
        ));
    }
    // The cast's names first: someone may be called anything.
    if let Some(who) = named(names, a) {
        let r = rest.to_lowercase();
        let has = |w: &[&str]| w.iter().any(|x| r.contains(x));
        let kind = if has(&["video", "clip"]) {
            SaidKind::Video
        } else if has(&["picture", "photo", "image", "selfie"]) {
            SaidKind::Picture
        } else {
            SaidKind::Words
        };
        let tone = (kind == SaidKind::Words && !r.is_empty()).then_some(r);
        return Some(Head::Said(Some(who), kind, tone));
    }
    if low.starts_with("picture now") {
        return Some(Head::Live(
            low.contains("new place") || low.contains("somewhere"),
        ));
    }
    if low.starts_with("video now") {
        return Some(Head::Said(None, SaidKind::Video, None));
    }
    match first.as_str() {
        "look" if !rest.is_empty() => return Some(Head::Look(rest.to_lowercase())),
        "wears" | "wearing" => {
            return Some(named(names, rest).map_or(Head::Drop, Head::Wears));
        }
        "place" if !rest.is_empty() => return Some(Head::Place(rest.to_string())),
        "show" if !rest.is_empty() => return Some(Head::Show(rest.to_lowercase())),
        "reply" => return Some(Head::Suggest),
        "title" => return Some(Head::Title),
        "around you" => return Some(Head::Said(None, SaidKind::Words, None)),
        _ => {}
    }
    (first == you.to_lowercase() || first == "you").then_some(Head::Drop)
}

/// A line's head and what follows it: "[Mira] Hi", or "Mira: Hi" (models drift).
fn split_head<'a>(line: &'a str, names: &[String], you: &str) -> Option<(Head, &'a str)> {
    let l = line.trim_start();
    let bare = l.trim_start_matches("**");
    if let Some(r) = bare.strip_prefix('[') {
        let (inner, after) = r.split_once(']')?;
        let after = after.trim_start_matches("**");
        let after = after.strip_prefix(':').unwrap_or(after);
        // "[Reply: Hi]", all of it inside.
        if after.trim().is_empty()
            && let Some((h, words)) = inner.split_once(':')
            && !words.trim().is_empty()
        {
            match h.trim().to_lowercase().as_str() {
                "reply" => return Some((Head::Suggest, words.trim())),
                "title" => return Some((Head::Title, words.trim())),
                // "[Wears: Mira, a green coat]"
                w @ ("wears" | "wearing" | "place") => {
                    if let Some((who, words)) = words.split_once([',', ':']) {
                        let h = head(&format!("{w}: {}", who.trim()), names, you)?;
                        return Some((h, words.trim()));
                    }
                }
                _ => {}
            }
        }
        return head(inner, names, you).map(|h| (h, after.trim_start()));
    }
    let (n, after) = bare.split_once(':')?;
    if n.contains(['*', '.', '?', '!', '"']) || n.split_whitespace().count() > 4 {
        return None;
    }
    let whole = names
        .iter()
        .find(|x| x.trim().eq_ignore_ascii_case(n.trim()))?;
    Some((
        Head::Said(Some(whole.clone()), SaidKind::Words, None),
        after.trim_start_matches("**").trim_start(),
    ))
}

/// "*waves* Hi" as an action and words, when it starts with one.
pub fn split_action(t: &str) -> Sent {
    let t = t.trim();
    if let Some(r) = t.strip_prefix('*')
        && let Some((a, rest)) = r.split_once('*')
        && !a.trim().is_empty()
        && !rest.contains('*')
    {
        return Sent {
            action: a.trim().into(),
            text: rest.trim().into(),
            when: String::new(),
        };
    }
    Sent {
        text: t.into(),
        ..Default::default()
    }
}

/// A suggested reply, without the quotation marks a model may put around all of it or
/// around the words after an action. A quote inside the words stays.
fn suggested(body: &str) -> Sent {
    let mut s = split_action(unquoted(body));
    s.text = unquoted(&s.text).to_string();
    s
}

fn unquoted(t: &str) -> &str {
    let t = t.trim();
    for (open, close) in [('"', '"'), ('\u{201c}', '\u{201d}')] {
        if let Some(inner) = t.strip_prefix(open).and_then(|r| r.strip_suffix(close))
            && !inner.trim().is_empty()
            && !inner.contains([open, close])
        {
            return inner.trim();
        }
    }
    t
}

/// A chat's name as written: one line, short, plain.
fn title(body: &str) -> Option<String> {
    let line = body.lines().next().unwrap_or_default();
    let t = unquoted(line.trim().trim_matches(['*', '[', ']', '<', '>']))
        .trim_end_matches('.')
        .trim();
    (!t.is_empty()).then(|| t.chars().take(60).collect())
}

/// Without the angle brackets a model may put around it (a heart, <3, stays).
fn unwrapped(body: &str) -> String {
    let b = body.trim();
    match b.strip_prefix('<') {
        Some(r) if !r.starts_with('3') => r.strip_suffix('>').unwrap_or(r).trim().to_string(),
        _ => b.to_string(),
    }
}

/// Reads a reply, or as much of one as has come (`done`: all of it). What can't be
/// placed stays with the message it's in; with nobody named, it's from `fallback`.
pub fn parse(text: &str, names: &[String], you: &str, done: bool) -> Reply {
    let mut out = Reply::default();
    let fallback = names.first().cloned();
    let mut cur: Option<(Head, String)> = None;
    let mut flush = |cur: &mut Option<(Head, String)>, last: bool| {
        let Some((h, body)) = cur.take() else { return };
        let body = unwrapped(&body);
        // A picture's words are only all there once something follows them.
        let whole = done || !last;
        match h {
            Head::Said(who, SaidKind::Words, tone) => {
                if !body.is_empty() {
                    out.says.push(Said {
                        who,
                        kind: SaidKind::Words,
                        text: body,
                        tone,
                    });
                }
            }
            Head::Said(who, kind, _) => {
                if !whole || !body.is_empty() {
                    out.says.push(Said {
                        who,
                        kind,
                        text: if whole { body } else { to_sentence(&body) },
                        tone: None,
                    });
                }
            }
            Head::Live(new) if whole => out.live = Some((body, new)),
            Head::Wears(who) if whole && !body.is_empty() => out.wears.push((who, body)),
            Head::Place(at) if whole && !body.is_empty() => out.places.push((at, body)),
            Head::Look(n) if whole && !body.is_empty() && out.looks.len() < 3 => {
                out.looks.push((n, body));
            }
            Head::Sends(who, kind) => out.sends = out.sends.take().or(Some((who, kind))),
            Head::Show(n) if whole => out.show = Some(n),
            Head::Suggest if whole && !body.is_empty() => {
                // A line on its own after the last one is the name asked for, its head
                // forgotten.
                let (words, after) = body.split_once("\n\n").unwrap_or((&body, ""));
                let after = after.trim();
                if last && out.title.is_none() && !after.is_empty() && !after.contains('\n') {
                    out.title = title(after);
                }
                if out.suggest.len() < 4 {
                    out.suggest.push(suggested(words));
                }
            }
            Head::Title if whole => {
                out.title = title(&body);
            }
            _ => {}
        }
    };
    let lines: Vec<&str> = text.split('\n').collect();
    for (i, line) in lines.iter().enumerate() {
        let last = i + 1 == lines.len();
        let t = line.trim_start().trim_start_matches("**");
        if let Some((h, rest)) = split_head(line, names, you) {
            flush(&mut cur, false);
            // Two heads on one line, "[Reply] [Mira: picture] ...": the second says what it is.
            let (h, rest) = match (h, split_head(rest, names, you)) {
                (Head::Suggest, Some((Head::Drop, words))) => (Head::Suggest, words),
                (Head::Suggest, Some((Head::Said(_, SaidKind::Words, _), _))) => (Head::Drop, ""),
                (Head::Suggest, Some(inner)) => inner,
                (h, _) => (h, rest),
            };
            cur = Some((h, rest.to_string()));
            continue;
        }
        // A head still coming in isn't shown half written.
        if last && !done && (t.starts_with('[') || line.trim() == "**" || line.trim() == "*") {
            continue;
        }
        match &mut cur {
            Some((_, body)) => {
                body.push('\n');
                body.push_str(line);
            }
            None if line.trim().is_empty() => {}
            None => {
                cur = Some((
                    Head::Said(fallback.clone(), SaidKind::Words, None),
                    line.to_string(),
                ));
            }
        }
    }
    flush(&mut cur, true);
    out
}

/// What a message says aloud: its words, without what's done.
pub fn spoken(text: &str) -> String {
    let mut out = String::new();
    for (i, part) in text.split('*').enumerate() {
        if i % 2 == 0 {
            out.push_str(part);
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Who of the cast a picture's words put in it (its sender too, when they speak of
/// themselves).
pub fn in_view(words: &str, sender: Option<&str>, cast: &[ObjectRev]) -> Vec<String> {
    let said: HashSet<String> = words
        .split(|c: char| !c.is_alphanumeric() && c != '\'')
        .map(|w| w.trim_end_matches("'s").to_lowercase())
        .collect();
    let of_self = ["i", "me", "my", "myself", "selfie"]
        .iter()
        .any(|w| said.contains(*w));
    cast.iter()
        .filter(|c| {
            name_words(&c.name)
                .first()
                .is_some_and(|f| said.contains(f))
                || (of_self && sender == Some(c.name.as_str()))
        })
        .map(|c| c.name.clone())
        .collect()
}

// What the client sees.

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SayView {
    pub who: Option<String>,
    pub text: String,
    /// A picture or video is being thought up (it has no id yet).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coming: Option<MediaKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media: Option<crate::view::MediaView>,
    /// It was deleted from the album.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub gone: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice: Option<crate::view::MediaView>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TurnView {
    pub id: String,
    pub at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sent: Option<Sent>,
    /// "Nina joined"
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event: Option<String>,
    pub says: Vec<SayView>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cut: bool,
    /// It and the turns beside it, when there are any.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub beside: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PersonView {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub face: Option<MediaId>,
    pub here: bool,
}

/// How far something being made is.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MakingView {
    pub media: MediaId,
    pub running: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<f32>,
    /// Taken up, and the model that makes it is still loading.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub loading: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ChatView {
    pub id: String,
    pub name: String,
    pub style: ChatStyle,
    pub voices: bool,
    pub you: String,
    pub people: Vec<PersonView>,
    /// Those of the scenario as it is now who aren't in this chat.
    pub others: Vec<PersonView>,
    /// The latest turns, oldest first, and how many there are.
    pub turns: Vec<TurnView>,
    pub total: usize,
    /// What's being written, and as much of the reply as has come.
    pub owed: Option<Owed>,
    /// The chat so far is being written down before the reply.
    pub remembering: bool,
    pub draft: Vec<SayView>,
    pub suggest: Vec<Sent>,
    /// New pictures come by themselves as things change.
    pub live_on: bool,
    /// The one picture or video on show: the last one made.
    pub current: Option<crate::view::MediaView>,
    /// The next live picture (being made, or failed).
    pub next: Option<crate::view::MediaView>,
    /// What the reader is waiting on, not put in the background.
    pub front: Vec<MediaId>,
    pub making: Vec<MakingView>,
    /// What's on its way (a message's, or the live picture) is being put in words now.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub describing: bool,
    pub notes: Vec<PrivateNote>,
    pub can_undo: bool,
    pub can_redo: bool,
}

/// A chat in the list of a scenario's.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ChatEntry {
    pub id: String,
    pub name: String,
    pub at: u64,
    /// The last thing written.
    pub last: String,
    pub turns: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AlbumEntry {
    pub media: crate::view::MediaView,
    /// "live", "picture" or "video".
    pub kind: String,
    pub at: u64,
    pub turn: String,
    pub who: Option<String>,
    /// Its place in the chat as it stands (undone and left turns aren't in it).
    pub on: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Found {
    pub turn: String,
    pub who: String,
    pub text: String,
    pub at: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names() -> Vec<String> {
        vec!["Mira Vance".into(), "Tom".into()]
    }

    #[test]
    fn a_reply_is_read() {
        let r = parse(
            "[Mira] *looks up* You're late.\nAgain.\n[Tom] He's always late.\n[Mira: picture] Mira at the stove, steam.\n[Picture now, new place] The yard at dusk.\n[Look: laughing] head thrown back\n[Show: Calm]\n[Reply] *shrug* Sorry.\n[Reply] Traffic.",
            &names(),
            "Sam",
            true,
        );
        assert_eq!(r.says.len(), 3);
        assert_eq!(r.says[0].who.as_deref(), Some("Mira Vance"));
        assert_eq!(r.says[0].text, "*looks up* You're late.\nAgain.");
        assert_eq!(r.says[2].kind, SaidKind::Picture);
        assert_eq!(r.live, Some(("The yard at dusk.".into(), true)));
        assert_eq!(r.looks, [("laughing".into(), "head thrown back".into())]);
        assert_eq!(r.show.as_deref(), Some("calm"));
        assert_eq!(r.suggest[0].action, "shrug");
        assert_eq!(r.suggest[1].text, "Traffic.");
    }

    #[test]
    fn a_name_comes_once_and_never_over_the_readers() {
        let r = parse(
            "[Tom] Hey\n[Reply] Hi\n[Title] \"Late at the harbour.\"",
            &names(),
            "Sam",
            true,
        );
        assert_eq!(r.title.as_deref(), Some("Late at the harbour"));
        assert_eq!((r.says.len(), r.suggest.len()), (1, 1));
        assert!(unnamed(&plain_name(1)) && unnamed("Chat 12"));
        for name in ["Chat", "Chat with Tom", "Chat 07", "The harbour"] {
            assert!(!unnamed(name), "{name}");
        }
    }

    #[test]
    fn what_was_sent_is_read_again_in_short() {
        let raw = "[Mira] Look.\n[Mira: video] She waves. Wide shot, dusk.\nThe sea.\n[Mira] See?\n[Reply] Nice.";
        let (words, sent) = without_sent(raw);
        assert_eq!(words, "[Mira] Look.\n[Mira] See?\n[Reply] Nice.");
        assert_eq!(sent, ["Mira sent a video: She waves."]);
    }

    #[test]
    fn what_is_sent_is_put_in_its_places() {
        let mut x = Sends {
            who: "Ines".into(),
            kind: MediaKind::Image,
            asked: true,
            elsewhere: false,
        };
        let raw = "[Ines: picture]\n[Wears: Ines] a navy cardigan\n[Place: the hall] narrow, green walls\nShe sits on the floor.\n\nOne candle.";
        let tidy = tidy_sent(raw, &x);
        let r = parse(&tidy, &["Ines".into()], "Sam", true);
        assert_eq!(r.says[0].text, "She sits on the floor. One candle.");
        assert_eq!(r.wears, [("Ines".into(), "a navy cardigan".into())]);
        assert_eq!(
            r.places,
            [("the hall".into(), "narrow, green walls".into())]
        );
        x.kind = MediaKind::Video;
        assert_eq!(tidy_sent("A spoon.", &x), "[Ines: video] A spoon.");
        (x.who, x.kind, x.elsewhere) = (String::new(), MediaKind::Image, true);
        assert_eq!(
            tidy_sent("[Picture now] A pier.\n[Look: sad] eyes down", &x),
            "[Picture now, new place] A pier.\n[Look: sad] eyes down"
        );
    }

    #[test]
    fn what_was_written_past_a_picture_is_not_in_it() {
        let x = Sends {
            who: "Mira".into(),
            kind: MediaKind::Image,
            asked: true,
            elsewhere: false,
        };
        let raw = "[Wears: Mira, a green coat, zipped]\n[Mira: picture] She leans.\nDark room.\n[Mira] *shrugs* Fine.\nIs it in focus?";
        let r = parse(&tidy_sent(raw, &x), &["Mira".into()], "Sam", true);
        assert_eq!(r.says.len(), 1);
        assert_eq!(r.says[0].text, "She leans. Dark room.");
        assert_eq!(r.wears, [("Mira".into(), "a green coat, zipped".into())]);
    }

    #[test]
    fn an_answer_to_pick_can_be_inside_its_brackets() {
        let r = parse(
            "[Mira] Hi.\n[Picture now]\n[Reply: *waves* Hello]\n[Reply] Bye\n[Title: Rain]",
            &["Mira".into()],
            "Sam",
            true,
        );
        assert_eq!((r.suggest.len(), r.suggest[0].text.as_str()), (2, "Hello"));
        assert_eq!(r.title.as_deref(), Some("Rain"));
        assert_eq!(r.live, Some((String::new(), false)));
    }

    #[test]
    fn the_reader_is_never_painted() {
        let w = unnamed_viewer("Mira hands Sam a mug; Samuel waits. Sam's hand.", "Sam");
        assert_eq!(
            w,
            "Mira hands the viewer a mug; Samuel waits. the viewer's hand."
        );
    }

    #[test]
    fn how_often_has_a_default() {
        // Saved before there was a choice.
        let old: ChatSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(old, ChatSettings::default());
    }

    #[test]
    fn suggested_replies_come_without_quotation_marks() {
        for (body, action, text) in [
            ("\"Traffic.\"", "", "Traffic."),
            ("\u{201c}Traffic.\u{201d}", "", "Traffic."),
            ("*shrugs* \"Sorry.\"", "shrugs", "Sorry."),
            ("\"*shrugs* Sorry.\"", "shrugs", "Sorry."),
            ("You said \"later\"", "", "You said \"later\""),
            ("\"Yes\" or \"no\"", "", "\"Yes\" or \"no\""),
            ("\"", "", "\""),
        ] {
            let r = parse(&format!("[Tom] Hey\n[Reply] {body}"), &names(), "Sam", true);
            assert_eq!(
                (r.suggest[0].action.as_str(), r.suggest[0].text.as_str()),
                (action, text),
                "{body}"
            );
        }
    }

    #[test]
    fn whatever_comes_is_taken() {
        // No layout at all: the first of the cast says it.
        let r = parse("Well, hello.", &names(), "Sam", true);
        assert_eq!(r.says[0].who.as_deref(), Some("Mira Vance"));
        // Another layout; words in brackets that name nobody stay words.
        let r = parse("**Tom:** Hey\n[sighs] fine", &names(), "Sam", true);
        assert_eq!(r.says.len(), 1);
        assert_eq!(r.says[0].text, "Hey\n[sighs] fine");
        let r = parse("[Tom] <*nods* Hey>\n[Mira] <3", &names(), "Sam", true);
        assert_eq!(
            (r.says[0].text.as_str(), r.says[1].text.as_str()),
            ("*nods* Hey", "<3")
        );
        // The reader's own words are never written for them.
        let r = parse("[Tom] Hey\n[Sam] I say hi", &names(), "Sam", true);
        assert_eq!(r.says.len(), 1);
    }

    #[test]
    fn it_shows_as_it_comes() {
        let whole = "[Mira] You came.\n[Tom: picture] Tom on the pier, waving.\n[Reply] Hi";
        for n in 0..=whole.len() {
            let r = parse(&whole[..n], &names(), "Sam", false);
            for s in &r.says {
                assert!(!s.text.contains('['), "a head half shown at {n}: {s:?}");
            }
        }
        let r = parse(
            "[Mira] You came.\n[Tom: picture] Tom on",
            &names(),
            "Sam",
            false,
        );
        assert_eq!(r.says[1].kind, SaidKind::Picture);
        assert_eq!(r.says[1].text, "", "its words aren't a message");
        assert_eq!(
            parse("[Mira] You ca", &names(), "Sam", false).says[0].text,
            "You ca"
        );
    }

    #[test]
    fn only_words_are_spoken() {
        assert_eq!(spoken("*leans in* Come here. *smiles*"), "Come here.");
        assert_eq!(spoken("*nods*"), "");
    }

    #[test]
    fn an_action_can_come_with_words() {
        let s = split_action("*reaches out a hand* Come with me.");
        assert_eq!(
            (s.action.as_str(), s.text.as_str()),
            ("reaches out a hand", "Come with me.")
        );
        // More than one: it stays as written.
        assert_eq!(split_action("*a* b *c*").action, "");
    }

    #[test]
    fn a_head_after_a_suggestions_head_counts() {
        let raw = "[Tom] Hey\n[Reply] Hello\n[Reply] [Sam] Bye\n[Reply] [Tom] Not hers to say\n\
                   [Reply] [Tom: picture] A candle in a cup.";
        let r = parse(raw, &names(), "Sam", true);
        let said: Vec<_> = r.suggest.iter().map(|s| s.text.as_str()).collect();
        assert_eq!(said, ["Hello", "Bye"]);
        assert_eq!(r.says.len(), 2);
        assert_eq!(r.says[1].kind, SaidKind::Picture);
        assert_eq!(r.says[1].text, "A candle in a cup.");
    }

    #[test]
    fn a_name_whose_head_was_forgotten_is_no_suggestion() {
        let raw = "[Tom] Hey\n[Reply] One\n[Reply] *nods* \"Two.\"\n\n[The Final Layer]";
        let r = parse(raw, &names(), "Sam", true);
        assert_eq!(r.title.as_deref(), Some("The Final Layer"));
        assert_eq!(r.suggest.len(), 2);
        assert_eq!(r.suggest[1].text, "Two.");
    }

    /// A photo of a boat sent in a waiting room: it's on show, but the next live picture
    /// goes on from the waiting room.
    #[test]
    fn a_live_picture_goes_on_from_a_live_one() {
        let mut g = Graph::default();
        for (id, at) in [("room", 1), ("boat", 2)] {
            let m = serde_json::from_value(serde_json::json!({
                "id": id, "kind": "image", "status": "ready", "caption": "", "objects": [],
                "prompt": "", "refs": [], "width": 8, "height": 8, "beat": null, "error": null,
                "at": at
            }))
            .unwrap();
            g.media.insert(id.into(), m);
        }
        let seen = ChatTurn {
            live: Some("room".into()),
            ..Default::default()
        };
        let sent = ChatTurn {
            live: Some("boat".into()),
            says: vec![Say {
                who: Some("Tom".into()),
                text: String::new(),
                media: Some("boat".into()),
                voice: None,
                unasked: false,
            }],
            ..Default::default()
        };
        let path = [&seen, &sent];
        assert_eq!(current(&g, &path).as_deref(), Some("boat"));
        assert_eq!(live_now(&g, &path).as_deref(), Some("room"));
    }

    #[test]
    fn a_branch_keeps_the_other() {
        let mut c = Chats::default();
        let t = |id: &str, parent: Option<&str>| ChatTurn {
            id: id.into(),
            chat: "c".into(),
            parent: parent.map(Into::into),
            ..Default::default()
        };
        for x in [
            t("a", None),
            t("b", Some("a")),
            t("b2", Some("a")),
            t("d", Some("b")),
        ] {
            c.add_turn(x);
        }
        assert_eq!(c.beside(&c.turns["b"]), ["b", "b2"]);
        assert_eq!(c.end_of("b"), "d");
        assert_eq!(c.path(Some("d")).len(), 3);
        c.forget("c");
        assert!(c.turns.is_empty() && c.after.is_empty());
    }
}
