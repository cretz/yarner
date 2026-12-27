//! The story graph: records as stored, and the in-memory graph they fold into.
//!
//! Everything is a record appended to the story's graph log, and the graph is the fold of
//! those records. Later records with the same id replace earlier ones, so replaying a
//! record twice changes nothing.
//!
//! - Beats form a DAG. A beat's exits (one per choice, or a single "continue") each lead to
//!   one or more versions of the next beat. Forking adds a version; rejoining points an exit
//!   at an existing beat.
//! - Overwriting a beat bumps its epoch: exits from older epochs are ignored.
//! - Prompts, objects and settings are revisions anchored at a beat (or the root) and apply
//!   to paths through that beat.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde::{Deserialize, Serialize};

pub type BeatId = String;
pub type MediaId = String;
pub type RevId = String;

pub fn new_id(prefix: &str) -> String {
    let b: [u8; 8] = yarner_format::crypto::random_array();
    format!("{prefix}{}", hex::encode(b))
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Where a revision applies from. `None` is the root: everywhere.
pub type Anchor = Option<BeatId>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    /// Only when (re)generating the anchor beat itself.
    Here,
    /// The anchor and everything after it.
    FromHere,
    /// Only the beat right after the anchor (whichever way the story goes from it).
    Next,
}

/// Well-known prompt ids.
pub const STORY_PROMPT: &str = "story";
pub const STYLE_PROMPT: &str = "style";
/// The author's guidance on when the story changes pictures and uses video.
pub const MEDIA_PROMPT: &str = "media";

/// The author's steer from play ("where the story goes from here on").
pub const STEER_PROMPT: &str = "steer";
/// The story's outline as the author rewrote it: it stands from its beat on, until the
/// storyteller, going on from it, writes it again (see [`crate::script::outline_at`]).
pub const OUTLINE_PROMPT: &str = "outline";
/// The author's direction for pictures and video from play ("she looks at the viewer"),
/// added word for word to every picture and video prompt from its beat on.
pub const PICTURE_PROMPT: &str = "pictures";

/// Used when the author hasn't written their own [`MEDIA_PROMPT`].
pub const DEFAULT_MEDIA_GUIDE: &str = "Pictures carry this story: change the picture whenever the place, the moment, the framing or who is in view changes, usually every 2 or 3 beats. Show an earlier picture again only while what it shows is still going on (cutting back to someone in a conversation who hasn't moved or changed); once anyone has done something, moved or changed, it's in the past, and this moment needs its own. Show the moment, not a posed portrait: anyone in the shot is caught in the middle of this beat, with a clear expression, where they look, their body language, and what they are doing and with whom. The viewer sees through the player's eyes: whoever speaks to the player looks straight at the viewer. Write every picture and video prompt in rich, concrete detail, since the picture model knows nothing of the story: who or what is in it and exactly how they look, their pose, expression and action, the place and its details, time of day and light, the mood, and the framing (close-up, medium or wide shot, angle). Every new picture must look clearly different from the recent ones, never a near copy: change the camera angle and distance (close-up, over the shoulder, low or high angle, wide), the facial expression, the pose and gesture, who is in focus, or the light. Draw everyone as the state sheet says they look now (clothes, hair, what they carry, any visible state), and describe it every time. Use a video only for the biggest moments, whose motion a still can't carry: something breaking, arriving, transforming, a chase, a big reveal; describe what moves and how, from start to end. Videos are very rare: at most one every 15 or 20 beats, many scenes have none, never for people just talking; when in doubt, use a picture.";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RefImage {
    pub media: MediaId,
    #[serde(default)]
    pub caption: String,
    /// What a picture drawn from it takes from it, in the author's words ("face only");
    /// empty: the model's call.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub use_for: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ObjectRev {
    pub id: String,
    pub rev: RevId,
    pub anchor: Anchor,
    pub name: String,
    pub description: String,
    #[serde(default)]
    pub refs: Vec<RefImage>,
    /// It speaks in the story (the author marks it so): it gets a voice section in setup.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub talks: bool,
    /// How it sounds and the clips it speaks from (`talks` only).
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    pub voice: Option<Voice>,
    #[serde(default)]
    pub removed: bool,
    pub at: u64,
}

/// A voice: how it sounds, in words, and a clip for each way it speaks. A line is spoken
/// in the voice of the clip of its delivery (the speech model copies a clip's voice and
/// its delivery, not just its timbre: one clip per mood keeps the voice and changes the
/// mood). With no clip made yet, lines are spoken from the description alone (close,
/// but not quite the same voice line to line).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Voice {
    /// How it sounds: "a warm, low woman's voice, a slight rasp, unhurried".
    #[serde(default)]
    pub description: String,
    /// What every made clip says (the same words in each delivery, so the clips differ
    /// only in how they're said).
    #[serde(default)]
    pub words: String,
    /// The ways it speaks, its usual one first.
    #[serde(default)]
    pub deliveries: Vec<Delivery>,
}

/// One way a voice speaks, and its clip.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Delivery {
    /// A short name the storyteller picks it by ("angry").
    pub name: String,
    /// How it's said, in words ("angry, sharp and raised").
    #[serde(default)]
    pub how: String,
    /// The clip (audio media: made from the description, or uploaded).
    #[serde(default)]
    pub clip: Option<MediaId>,
    /// What the clip says (its transcript: with it the speech model carries the clip's
    /// delivery over too).
    #[serde(default)]
    pub words: String,
}

impl Voice {
    /// The delivery a line asks for by name, else the usual one.
    pub fn delivery(&self, name: Option<&str>) -> Option<&Delivery> {
        let want = name.map(|n| n.trim().to_lowercase());
        want.and_then(|w| {
            self.deliveries
                .iter()
                .find(|d| d.name.trim().to_lowercase() == w)
        })
        .or_else(|| self.deliveries.first())
    }
}

/// The deliveries a new voice starts with (the author changes, adds or removes any).
pub const DEFAULT_DELIVERIES: [(&str, &str); 6] = [
    ("natural", "speaking naturally, calm and even"),
    ("happy", "happy and warm, smiling as they speak"),
    ("sad", "sad and subdued, close to tears"),
    ("angry", "angry, sharp and raised"),
    ("scared", "frightened, tense and breathless"),
    ("whispering", "whispering softly, close and secret"),
];

/// What a new voice's clips say: about six seconds, a little of everything.
pub const DEFAULT_VOICE_WORDS: &str = "I wasn't sure you'd come. Well, you're here now, so listen closely, because I'll only say this once.";

/// A field an older build wrote in another shape (an object's `voice` was once a
/// string): read as unset rather than dropping the whole record.
fn lenient<'de, D, T>(d: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned,
{
    let v = serde_json::Value::deserialize(d)?;
    Ok(serde_json::from_value(v).ok())
}

impl ObjectRev {
    /// Its voice's clips.
    pub fn clips(&self) -> impl Iterator<Item = &MediaId> {
        self.voice
            .iter()
            .flat_map(|v| v.deliveries.iter().filter_map(|d| d.clip.as_ref()))
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PromptRev {
    pub id: String,
    pub rev: RevId,
    pub anchor: Anchor,
    pub scope: Scope,
    pub text: String,
    pub at: u64,
}

/// What a project is, picked when it's made and never changed: a story (read screen by
/// screen, with choices) or a movie (video clips watched as one film). To the person
/// they're different things; underneath, a movie's clips are kept as beats.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    #[default]
    Story,
    Movie,
    /// A station: songs made one after another from its vibe, kept in its library.
    Radio,
    /// A chat scenario: its cast and situation, and the chats started from it.
    Chat,
}

/// A project's settings: what both kinds have (models, size), and each kind's own
/// (only its kind's are shown or used). Kept flat when saved.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    pub text_model: String,
    pub image_model: String,
    pub image_edit_model: String,
    /// Video with references (a movie's every clip; a story's video with references).
    pub video_ref_model: String,
    pub width: u32,
    pub height: u32,
    /// How it's framed: its pictures' shape, and how it's shown on a phone.
    #[serde(default)]
    pub orientation: Orientation,
    /// LoRA adapters switched on, by picture/video model id (vault entries; only these
    /// are used, each at its weight). Needs the vault password set to take effect.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub loras: std::collections::BTreeMap<String, Vec<Lora>>,
    /// Videos' own size; unset = the pictures' size (see `size_for`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video_size: Option<(u32, u32)>,
    /// Speech in a clip's voice (a cast member's voice clips are made with it).
    #[serde(default = "default_voice_model")]
    pub voice_model: String,
    /// Speech from a description (voice design): makes the clips, and speaks for a voice
    /// with none made.
    #[serde(default = "default_voice_design_model")]
    pub voice_design_model: String,
    #[serde(flatten)]
    pub story: StorySettings,
    #[serde(flatten)]
    pub movie: MovieSettings,
    #[serde(flatten)]
    pub radio: RadioSettings,
    #[serde(flatten)]
    pub chat: crate::chat::ChatSettings,
    /// Saved before kinds were fixed: a movie was a story with this switched on. Read
    /// only (see [`Graph::kind`]).
    #[serde(default, rename = "movie", skip_serializing)]
    pub legacy_movie: bool,
}

/// A story's own settings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StorySettings {
    /// Video without references.
    #[serde(default = "default_video_model")]
    pub video_model: String,
    /// Allow the LLM to ask for video.
    #[serde(default = "yes")]
    pub video: bool,
    /// Let the text model reason before each beat (thinking mode). Slower; off by default.
    #[serde(default)]
    pub think: bool,
    /// Beats that must pass after a new picture before the next one (0 = no limit).
    #[serde(default = "default_picture_gap")]
    pub picture_gap: u32,
    /// Most beats one picture stays on screen before it must change (0 = no limit).
    #[serde(default = "default_picture_max")]
    pub picture_max: u32,
    /// Most beats in a row without a choice before one must be offered (0 = never
    /// forced).
    #[serde(default = "default_choice_max")]
    pub choice_max: u32,
    /// The story can't end before this many beats (0 = any time).
    #[serde(default = "default_min_beats")]
    pub min_beats: u32,
    /// Generating in the background: which of the unwritten screens go first. Only the
    /// order of the work, so never part of what makes written text stale.
    #[serde(default)]
    pub fill_order: FillOrder,
    /// At a decision, the player may write their own choice instead of picking one.
    #[serde(default = "yes")]
    pub own_choices: bool,
    /// Speak the lines of talking characters aloud.
    #[serde(default = "yes")]
    pub voices: bool,
    /// Sound effects and background sounds the storyteller asks for.
    #[serde(default = "yes")]
    pub sounds: bool,
    /// The talking object whose voice reads the narration (`None`: narration is silent).
    /// That object is only a voice: the storyteller isn't told about it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub narrator: Option<String>,
    #[serde(default = "default_sound_model")]
    pub sound_model: String,
}

/// A movie's own settings (see `crate::movie`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MovieSettings {
    /// The longest clip (seconds; the video model's own limit still holds).
    #[serde(default = "default_clip_secs")]
    pub clip_secs: f32,
    /// The longest unbroken take, in clips (1: every clip starts afresh). Each clip
    /// after the first in a take starts from the one before's last frame, and remaking a
    /// clip remakes the rest of its take: short takes keep a redo small.
    #[serde(default = "default_take_clips")]
    pub take_clips: u32,
    /// The shortest and longest length (minutes): the storyteller is told the film ends
    /// between them and paces it; it can end from the shortest, and must by the longest.
    #[serde(default = "default_min_minutes")]
    pub min_minutes: f32,
    #[serde(default = "default_max_minutes")]
    pub max_minutes: f32,
    /// Most shots in one clip (cuts inside it, in one go of the video model; 1: each clip
    /// is one unbroken shot).
    #[serde(default = "default_clip_shots")]
    pub clip_shots: u32,
    /// The whole movie is one unbroken chain: every clip after the first carries on from
    /// the last frame of the one before (cuts inside a clip as `clip_shots` allows).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub one_take: bool,
    /// The movie's script is read again by its writer as a hard editor, and rewritten,
    /// before its clips are planned (was: the text model reasons before planning).
    #[serde(default = "yes")]
    pub plan_think: bool,
    /// The plan gives each moment of a clip its length, and a clip runs as long as its
    /// moments add up to (off: the plan gives each clip its length).
    #[serde(default = "yes")]
    pub plan_paced: bool,
}

fn default_video_model() -> String {
    "fasth3-trim".into()
}

fn default_clip_shots() -> u32 {
    3
}

fn default_clip_secs() -> f32 {
    15.0
}

fn default_take_clips() -> u32 {
    2
}

fn default_min_minutes() -> f32 {
    4.0
}

fn default_max_minutes() -> f32 {
    6.0
}

fn default_voice_model() -> String {
    "qwen3-tts".into()
}

fn default_voice_design_model() -> String {
    "qwen3-tts-design".into()
}

fn default_sound_model() -> String {
    "moss-sfx".into()
}

impl Settings {
    /// A movie's shortest and longest length, in seconds (the longest never below the
    /// shortest).
    pub fn movie_secs(&self) -> (f32, f32) {
        let (min, max) = (self.movie.min_minutes, self.movie.max_minutes);
        let min = min.max(0.5) * 60.0;
        (min, (max * 60.0).max(min))
    }

    /// The size a new picture or video is made at: the story's, unless videos have
    /// their own.
    pub fn size_for(&self, kind: MediaKind) -> (u32, u32) {
        match (kind, self.video_size) {
            (MediaKind::Video, Some(s)) => s,
            _ => (self.width, self.height),
        }
    }
}

/// A LoRA adapter to blend in: a vault entry, at a weight.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Lora {
    pub id: String,
    pub weight: f64,
}

fn yes() -> bool {
    true
}

/// How generating in the background fills the story out (near a reader, what they need
/// always comes first, whichever this is).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FillOrder {
    /// On down the line just written (its session state is kept: fastest per screen),
    /// to an ending before going back for the options left behind.
    Deep,
    /// The likeliest unwritten screens first, the line just written a little favored.
    #[default]
    Balanced,
    /// The options left behind first: the story filled level by level, shallowest
    /// first (each screen re-read from the start: slower per screen).
    Wide,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Orientation {
    #[default]
    Landscape,
    Portrait,
}

fn default_picture_gap() -> u32 {
    0
}

/// A safety net, not a pace (that's the author's guidance): 2026-11-21 alpha, left to
/// it, the model kept one picture for 10+ beats. The author can set it, 0 = never forced.
fn default_picture_max() -> u32 {
    8
}

/// A safety net, not a pace (that's the prompt's "one beat in three or four"): 2026-11-24
/// alpha, left to it, the model offered choices on 4 of 63 beats, once after 24 in a row.
fn default_choice_max() -> u32 {
    6
}

/// 2026-11-21 alpha: stories ended far too soon.
fn default_min_beats() -> u32 {
    40
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            text_model: "gemma-4-26b-a4b".into(),
            // Both take reference images (characters stay themselves picture to picture).
            image_model: "qwen-image-2.1-turbo".into(),
            image_edit_model: "qwen-image-2.1-turbo".into(),
            video_ref_model: "fasth3-omni".into(),
            // 480p: the floor for the video models (thinfer's presets); multiples of 16.
            width: 832,
            height: 480,
            orientation: Orientation::Landscape,
            loras: Default::default(),
            video_size: None,
            voice_model: default_voice_model(),
            voice_design_model: default_voice_design_model(),
            story: StorySettings::default(),
            movie: MovieSettings::default(),
            radio: RadioSettings::default(),
            chat: Default::default(),
            legacy_movie: false,
        }
    }
}

impl Default for StorySettings {
    fn default() -> Self {
        Self {
            video_model: default_video_model(),
            video: true,
            think: false,
            picture_gap: default_picture_gap(),
            picture_max: default_picture_max(),
            choice_max: default_choice_max(),
            min_beats: default_min_beats(),
            fill_order: FillOrder::default(),
            own_choices: true,
            voices: true,
            sounds: true,
            narrator: None,
            sound_model: default_sound_model(),
        }
    }
}

impl Default for MovieSettings {
    fn default() -> Self {
        Self {
            clip_secs: default_clip_secs(),
            take_clips: default_take_clips(),
            min_minutes: default_min_minutes(),
            max_minutes: default_max_minutes(),
            clip_shots: default_clip_shots(),
            one_take: false,
            plan_think: true,
            plan_paced: true,
        }
    }
}

/// A radio station's own settings (see `crate::radio`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RadioSettings {
    /// The model that makes the songs.
    #[serde(default = "default_music_model")]
    pub music_model: String,
    /// The longest a song runs (seconds; the DJ picks each one's length up to this).
    #[serde(default = "default_song_secs")]
    pub song_secs: f32,
    /// A recording every song takes its sound after (an uploaded audio media id).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub station_reference: Option<MediaId>,
    /// Songs from the library come round again.
    #[serde(default = "yes")]
    pub replay: bool,
    /// One song in this many is from the library (when there's one to play).
    #[serde(default = "default_replay_every")]
    pub replay_every: u32,
    /// A song isn't played again within this many songs of the last time.
    #[serde(default = "default_no_repeat")]
    pub no_repeat: u32,
    /// New songs kept made ahead of the listener.
    #[serde(default = "default_songs_ahead")]
    pub songs_ahead: u32,
}

fn default_music_model() -> String {
    "acestep-1.5-turbo".into()
}
fn default_song_secs() -> f32 {
    150.0
}
fn default_replay_every() -> u32 {
    4
}
fn default_no_repeat() -> u32 {
    10
}
fn default_songs_ahead() -> u32 {
    2
}

impl Default for RadioSettings {
    fn default() -> Self {
        Self {
            music_model: default_music_model(),
            song_secs: default_song_secs(),
            station_reference: None,
            replay: true,
            replay_every: default_replay_every(),
            no_repeat: default_no_repeat(),
            songs_ahead: default_songs_ahead(),
        }
    }
}

/// A song a station made, kept in its library.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Song {
    pub id: String,
    pub title: String,
    /// One sentence about it, for the library.
    pub description: String,
    /// The music in words, as the music model is given it.
    pub caption: String,
    /// What's sung (section tags on their own lines); empty for an instrumental.
    #[serde(default)]
    pub lyrics: String,
    pub seconds: f32,
    /// Its audio.
    pub media: MediaId,
    /// The listener's request it was made for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request: Option<String>,
    /// Liked (true), didn't like (false), or no opinion given (none).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub liked: Option<bool>,
    /// A reaction was given (no opinion counts).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reacted: bool,
    pub at: u64,
}

/// A listener's request: what they asked for, and a recording to take after.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SongRequest {
    pub id: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference: Option<MediaId>,
    pub at: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SettingsRev {
    pub rev: RevId,
    pub anchor: Anchor,
    pub settings: Settings,
    pub at: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Line {
    /// `None` is narration.
    #[serde(default)]
    pub speaker: Option<String>,
    pub text: String,
    /// How it's said: one of the speaker's deliveries by name ("angry"), for voices.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tone: Option<String>,
}

/// What a beat shows.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Show {
    /// Keep whatever is on screen.
    Keep,
    /// Show existing media again.
    Reuse { media: MediaId },
    /// Show media this beat asked for.
    New { media: MediaId },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Choice {
    pub label: String,
    /// The LLM's guess of how likely the player picks it (speculation order).
    #[serde(default)]
    pub likely: Option<f32>,
    /// Written by the player in their own words (not offered by the storyteller).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub own: bool,
    /// The storyteller's judgment of its significance: true, it sends the story its own
    /// way for good (its branch never rejoins); false, a side path that flows back. None:
    /// written before the tag (passing).
    #[serde(
        default,
        alias = "stays_apart",
        skip_serializing_if = "Option::is_none"
    )]
    pub lasting: Option<bool>,
    /// What comes of it, as planned when it was offered: its own way, until the ways meet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub way: Option<String>,
    /// What stays of it for later scenes (what someone will remember, what they have now).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub leaves: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Next {
    Continue,
    Choices {
        choices: Vec<Choice>,
        /// What the story goes on to whichever is picked: each pick is a way of its own
        /// that comes back to it (see `open_forks`). None: written before ways met.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        meets: Option<String>,
    },
    /// What the player picked at an earlier choice (`on`) decides how it goes on: one exit
    /// for each of its options, taken by whoever picked it (nobody is asked), and the ways
    /// meet again.
    Depends {
        on: BeatId,
        /// The options' labels, by exit.
        ways: Vec<String>,
        #[serde(default)]
        meets: String,
        /// What each pick brings now, by exit.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        so: Vec<String>,
    },
    /// Continue into an existing beat (exit 0 leads there).
    Rejoin {
        beat: BeatId,
    },
    End,
}

impl Next {
    pub fn exits(&self) -> usize {
        match self {
            Next::Continue | Next::Rejoin { .. } => 1,
            Next::Choices { choices, .. } => choices.len(),
            Next::Depends { ways, .. } => ways.len(),
            Next::End => 0,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct StateOps {
    #[serde(default)]
    pub set: BTreeMap<String, String>,
    #[serde(default)]
    pub clear: Vec<String>,
}

/// The state sheet's changes in one beat: who or what -> attribute -> value ("" clears
/// it). How everyone and everything is right now (looks, clothes, what they hold, where
/// they are, how they feel about the player) and what the story must remember.
pub type Sheet = BTreeMap<String, BTreeMap<String, String>>;

/// A scene's plan, written by the beat that opens it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ScenePlan {
    pub title: String,
    #[serde(default, rename = "where")]
    pub place: String,
    #[serde(default)]
    pub who: Vec<String>,
    /// What the scene is for.
    #[serde(default)]
    pub point: String,
    /// How it ends.
    #[serde(default)]
    pub ends: String,
}

/// One edge out of a beat: `from` at `epoch`, exit `exit`, to `to`.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Edge {
    pub from: BeatId,
    pub epoch: u32,
    pub exit: usize,
    pub to: BeatId,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Beat {
    pub id: BeatId,
    /// The edge this beat was generated for. `None` for the opening beat.
    pub origin: Option<(BeatId, u32, usize)>,
    /// Bumped by overwrite. Exits recorded under older epochs no longer count.
    pub epoch: u32,
    pub lines: Vec<Line>,
    pub show: Show,
    #[serde(default)]
    pub state: StateOps,
    #[serde(default)]
    pub summary: Option<String>,
    #[serde(default)]
    pub label: Option<String>,
    pub next: Next,
    /// Revisions in effect when this content was generated.
    #[serde(default)]
    pub used: Vec<RevId>,
    /// Speculative: generated for an exit no player has taken yet.
    pub pending: bool,
    pub at: u64,
    /// The chat this beat came from: the user turn it answered and the raw reply, so the
    /// conversation can be rebuilt exactly when the backend's cached state is gone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply: Option<String>,
    /// Hash of the system prompt it was written under; a chat segment ends where it
    /// changes.
    #[serde(default)]
    pub sys: u64,
    /// First beat of a chat segment (its turn carries the full context).
    #[serde(default)]
    pub seg_start: bool,
    /// It was an ending, and the reader chose to keep going from it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub kept_going: bool,
    /// Each line's spoken clip (audio media), by line; `None`: not spoken.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub voices: Vec<Option<MediaId>>,
    /// Sounds it plays (audio media), each from one of its lines on.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sounds: Vec<SoundCue>,
    /// It opens a scene: the scene's plan (its title is also `label`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scene: Option<ScenePlan>,
    /// The bigger story as the storyteller sees it from here on (written before a scene
    /// opens, for itself: what's really going on, where it's heading).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arc: Option<String>,
    /// The turn that wrote it and its reply, as they were (the conversation is rebuilt
    /// from them, see `turn`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arc_chat: Option<Box<(String, String)>>,
    /// The story from this scene to its end, scene by scene, with its forks (written
    /// before the scene, whenever what stood no longer fits).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outline: Option<String>,
    /// The scene from here on, moment by moment (written with `arc`, or for a way of the
    /// reader's own).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub script: Option<Box<crate::script::Script>>,
    /// Which moment of the script it is (see [`crate::script::Script`]): the moment, then
    /// for each way it's on the option and the moment there.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub moment: Vec<usize>,
    /// It ends its scene (`summary` is the scene's summary); what follows opens the next.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ends_scene: bool,
    /// The way the choice in this beat (its id) opened has played out: what follows is
    /// where all its ways meet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub back: Option<BeatId>,
    /// Changes to the state sheet.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub sheet: Sheet,
    /// A movie's clip: how it joins the one before, and the storyteller's notebook.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clip: Option<Clip>,
    /// How long writing it took (seconds, from asking to written, retries included).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub took_secs: Option<f32>,
}

/// How a movie clip follows the one before.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Join {
    /// A new start: another angle, place or moment (painted from the references).
    #[default]
    Cut,
    /// Picks up from the last frame of the clip before (one unbroken take).
    Continue,
}

/// A movie clip's particulars (the clip itself is its beat's video).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Clip {
    pub join: Join,
    /// Who speaks in it (their voices go to the video model).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub speaking: Vec<String>,
    /// The storyteller's notebook (movies written before the plan: kept, no longer
    /// written).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub notebook: String,
    /// The film's plan, on the clip it starts at (the first, or where the rest was
    /// planned again).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<Box<crate::movie::FilmPlan>>,
    /// The clip as the storyteller wrote it out (its video prompt is made from it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<Box<crate::movie::ClipText>>,
}

impl Beat {
    /// Its audio: every line's clip and every sound.
    pub fn audio(&self) -> impl Iterator<Item = &MediaId> {
        self.voices
            .iter()
            .flatten()
            .chain(self.sounds.iter().map(|s| &s.media))
    }
}

/// A sound a beat plays: once when its line shows, or a background loop from that line
/// until another loop takes over or the scene changes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SoundCue {
    pub media: MediaId,
    #[serde(default)]
    pub line: u32,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub looped: bool,
}

/// What an audio clip is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AudioRole {
    /// A voice's clip (one delivery of it), made in setup or uploaded.
    Voice,
    /// A beat's line, spoken.
    Line,
    /// A sound effect or background sound.
    Sound,
}

/// An audio clip's particulars.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AudioMeta {
    pub role: AudioRole,
    /// What's said (a voice clip, a line), or the sound in words.
    #[serde(default)]
    pub words: String,
    /// How it's said, in words: the voice and delivery (speech from a description).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub how: String,
    /// What the reference clip says (its transcript), for speech in its voice.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub ref_words: String,
    /// A sound that loops seamlessly.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub looped: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaKind {
    Image,
    Video,
    Audio,
    /// A song (a radio station's).
    Music,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaStatus {
    Requested,
    Ready,
    Failed,
}

/// A catalog entry: generated or uploaded media.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Media {
    pub id: MediaId,
    pub kind: MediaKind,
    pub status: MediaStatus,
    #[serde(default)]
    pub blob: Option<String>,
    /// A video's last frame (PNG, lossless; a blob like any other): what a movie clip
    /// carrying on from it starts from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_frame: Option<String>,
    #[serde(default)]
    pub mime: Option<String>,
    #[serde(default)]
    pub caption: String,
    #[serde(default)]
    pub objects: Vec<String>,
    /// The generation prompt (empty for uploads).
    #[serde(default)]
    pub prompt: String,
    /// Media used as references.
    #[serde(default)]
    pub refs: Vec<MediaId>,
    pub width: u32,
    pub height: u32,
    /// The beat that asked for it, if any.
    #[serde(default)]
    pub beat: Option<BeatId>,
    #[serde(default)]
    pub error: Option<String>,
    pub at: u64,
    /// Its prompt was written out in full by the shot step (`crate::shot`): it already
    /// says how everyone looks, so the descriptions and notes aren't added again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub detailed: bool,
    /// A video's length, as the storyteller asked (clamped; unset = the default).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seconds: Option<f32>,
    /// A video's length as made (models run a little long), read from the file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub made_secs: Option<f32>,
    /// Audio: what it is and how it's made.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio: Option<AudioMeta>,
    /// A movie clip that continues a take: it starts from the last frame of this beat's
    /// video.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<BeatId>,
    /// How a picture or video was made and tried again (see `Made`).
    #[serde(default, skip_serializing_if = "Made::is_empty")]
    pub made: Made,
}

/// What a picture or video was made from, and its earlier tries (2026-11-25, user: see
/// the prompt of the picture on screen, and try a strange one again, its prompt changed
/// or not). Media made before has none of it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Made {
    /// What went to the generator for the take on screen, word for word.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sent: Option<Sent>,
    /// Being made again: the take on screen stays (everywhere, nobody waits for it)
    /// until the new one is made, then that one takes its place.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub redo: Option<Redo>,
    /// The last try again failed (the take on screen stayed).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub redo_failed: Option<String>,
    /// Earlier takes, oldest first (trying again keeps them, to put one back).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub earlier: Vec<Take>,
    /// Times tried again or put back: the take's number (a take made for an earlier try
    /// is dropped; pages load the picture again when it changes).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub tries: u32,
    /// How long the take on screen took to make (seconds, from sending it to made).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub took_secs: Option<f32>,
    /// When the take on screen was finished.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<u64>,
    /// It failed and the author goes on without it (till then the story waits for them).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub without: bool,
}

impl Made {
    pub fn is_empty(&self) -> bool {
        self == &Made::default()
    }
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

/// A try again under way.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Redo {
    /// The author's own prompt: sent as is, nothing added to it (`None`: put together
    /// afresh from the story as it stands).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
}

/// What a picture or video was made from: the generator's input as sent.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Sent {
    pub prompt: String,
    pub model: String,
    /// Reference pictures, in the prompt's order (<image1> first).
    #[serde(default)]
    pub refs: Vec<MediaId>,
    /// LoRA adapters asked for (ids; used only with the vault open).
    #[serde(default)]
    pub loras: Vec<String>,
    /// Voice clips given to a video.
    #[serde(default)]
    pub voices: usize,
    /// A clip continuing a take: which take of the clip before it started from (that
    /// video's id and `Made::tries`; a new take of that one means this one is made again).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_take: Option<String>,
    pub at: u64,
}

/// An earlier take of a picture or video.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Take {
    pub blob: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_frame: Option<String>,
    #[serde(default)]
    pub mime: Option<String>,
    #[serde(default)]
    pub sent: Option<Sent>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum Record {
    /// What the project is (written once, when it's made).
    Kind {
        kind: Kind,
    },
    Object(ObjectRev),
    Prompt(PromptRev),
    Settings(SettingsRev),
    /// Drop revisions ("make this the version everywhere" retires the others).
    Retire {
        revs: Vec<RevId>,
    },
    Beat(Beat),
    Edge(Edge),
    /// A pending beat was reached by a player.
    Taken {
        beat: BeatId,
    },
    Media(Media),
    /// The author marked the story finished (nothing new is written), or not any more.
    Finished {
        on: bool,
    },
    /// A station's song, written and its audio asked for (again: its reaction changed).
    Song(Song),
    /// Songs deleted from a station's library.
    SongsGone {
        ids: Vec<String>,
    },
    /// A listener's request for a song.
    Request(SongRequest),
    /// A chat started, where it stands, its turns, and what's remembered of it.
    Chat(crate::chat::ChatStart),
    ChatState(crate::chat::ChatState),
    ChatTurn(crate::chat::ChatTurn),
    ChatMemory(crate::chat::ChatMemory),
    /// A chat deleted, with everything in it.
    ChatGone {
        id: String,
    },
    /// Media deleted for good.
    MediaGone {
        ids: Vec<MediaId>,
    },
}

/// The folded graph.
#[derive(Clone, Default, Debug)]
pub struct Graph {
    pub beats: HashMap<BeatId, Beat>,
    /// (from, epoch, exit) -> versions, oldest first.
    pub edges: HashMap<(BeatId, u32, usize), Vec<BeatId>>,
    pub objects: Vec<ObjectRev>,
    pub prompts: Vec<PromptRev>,
    pub settings: Vec<SettingsRev>,
    pub retired: HashSet<RevId>,
    pub media: HashMap<MediaId, Media>,
    pub root: Option<BeatId>,
    /// Versions of the opening, oldest first (the root, then forks of it: edges from "").
    pub openings: Vec<BeatId>,
    /// What the project is, as written when it was made (see [`Graph::kind`]).
    pub kind: Option<Kind>,
    /// Marked finished by the author: nothing new is written (what's written still gets
    /// its pictures and voices).
    pub finished: bool,
    /// A station's songs, in the order they were made.
    pub songs: Vec<Song>,
    /// A station's requests (one is done once a song names it).
    pub requests: Vec<SongRequest>,
    /// A scenario's chats.
    pub chats: crate::chat::Chats,
}

impl Graph {
    /// What the project is: as written when it was made, or, saved before kinds were
    /// fixed, as its settings everywhere had it then.
    pub fn kind(&self) -> Kind {
        self.kind.unwrap_or_else(|| {
            if Resolver::new(self, &[], None).settings().legacy_movie {
                Kind::Movie
            } else {
                Kind::Story
            }
        })
    }

    pub fn apply(&mut self, r: Record) {
        match r {
            Record::Kind { kind } => {
                // Fixed once made: a later one changes nothing.
                self.kind.get_or_insert(kind);
            }
            Record::Finished { on } => self.finished = on,
            Record::Song(s) => upsert(&mut self.songs, s, |a, b| a.id == b.id),
            Record::SongsGone { ids } => self.songs.retain(|s| !ids.contains(&s.id)),
            Record::Request(r) => upsert(&mut self.requests, r, |a, b| a.id == b.id),
            Record::Object(o) => upsert(&mut self.objects, o, |a, b| a.rev == b.rev),
            Record::Prompt(p) => upsert(&mut self.prompts, p, |a, b| a.rev == b.rev),
            Record::Settings(s) => upsert(&mut self.settings, s, |a, b| a.rev == b.rev),
            Record::Retire { revs } => self.retired.extend(revs),
            Record::Beat(mut b) => {
                if b.origin.is_none() && self.root.is_none() {
                    self.root = Some(b.id.clone());
                    self.openings.insert(0, b.id.clone());
                }
                if let Some(old) = self.beats.get(&b.id) {
                    // A taken beat never goes back to pending.
                    b.pending &= old.pending;
                }
                self.beats.insert(b.id.clone(), b);
            }
            Record::Edge(e) => {
                // A fork of the opening: another version of it.
                if e.from.is_empty() && !self.openings.contains(&e.to) {
                    self.openings.push(e.to.clone());
                }
                let v = self.edges.entry((e.from, e.epoch, e.exit)).or_default();
                if !v.contains(&e.to) {
                    v.push(e.to);
                }
            }
            Record::Taken { beat } => {
                if let Some(b) = self.beats.get_mut(&beat) {
                    b.pending = false;
                }
            }
            Record::Media(m) => {
                self.media.insert(m.id.clone(), m);
            }
            Record::Chat(c) => {
                self.chats.starts.insert(c.id.clone(), c);
            }
            Record::ChatState(s) => {
                self.chats.states.insert(s.id.clone(), s);
            }
            Record::ChatTurn(t) => self.chats.add_turn(t),
            Record::ChatMemory(m) => {
                self.chats.memories.insert(m.turn.clone(), m);
            }
            Record::ChatGone { id } => self.chats.forget(&id),
            Record::MediaGone { ids } => self.media.retain(|id, _| !ids.contains(id)),
        }
    }

    /// Versions of the beat behind `exit` of `from` (current epoch), oldest first.
    pub fn versions(&self, from: &str, exit: usize) -> &[BeatId] {
        // The opening's versions ("before the opening" is the empty id).
        if from.is_empty() {
            return &self.openings;
        }
        let Some(b) = self.beats.get(from) else {
            return &[];
        };
        self.edges
            .get(&(from.to_string(), b.epoch, exit))
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    /// The beat a path step leads to: the chosen version, else the newest.
    pub fn follow(&self, from: &str, exit: usize, version: Option<&str>) -> Option<&Beat> {
        let vs = self.versions(from, exit);
        let id = version
            .filter(|v| vs.iter().any(|x| x == v))
            .or_else(|| vs.last().map(String::as_str))?;
        self.beats.get(id)
    }

    /// Can `from` reach any beat in `targets` (including itself) through current exits?
    pub fn reaches_any(&self, from: &str, targets: &HashSet<&str>) -> bool {
        let mut seen = HashSet::new();
        let mut stack = vec![from.to_string()];
        while let Some(id) = stack.pop() {
            if targets.contains(id.as_str()) {
                return true;
            }
            if !seen.insert(id.clone()) {
                continue;
            }
            if let Some(b) = self.beats.get(&id) {
                for exit in 0..b.next.exits() {
                    stack.extend(self.versions(&id, exit).iter().cloned());
                }
            }
        }
        false
    }

    /// Every beat reachable from the root through current-epoch exits.
    /// What was given up on for a screen (or a song) and the author hasn't said what to do
    /// about, oldest first.
    pub fn given_up(&self) -> Vec<&Media> {
        let failed = |m: &&Media| m.status == MediaStatus::Failed && !m.made.without;
        if !self.media.values().any(|m| failed(&m)) {
            return vec![];
        }
        let live = self.reachable();
        let mut v: Vec<&Media> = self
            .media
            .values()
            .filter(failed)
            .filter(|m| match m.kind {
                MediaKind::Music => self.songs.iter().any(|s| s.media == m.id),
                _ => m.beat.as_ref().is_some_and(|b| {
                    live.contains(b)
                        // Its screen still shows or plays it (not from before a rewrite).
                        && self.beats.get(b).is_some_and(|b| {
                            matches!(&b.show, Show::New { media } | Show::Reuse { media } if *media == m.id)
                                || b.audio().any(|a| *a == m.id)
                        })
                }),
            })
            .collect();
        v.sort_by(|a, b| (a.at, &a.id).cmp(&(b.at, &b.id)));
        v
    }

    /// Nothing more is made ahead: something failed for good and the author has yet to
    /// say what to do (2026-12-25 alpha: a story went on over black screens). A station
    /// has its own rule (`radio::failing`); a chat goes on around what failed.
    pub fn stopped(&self) -> bool {
        !matches!(self.kind(), Kind::Radio | Kind::Chat) && !self.given_up().is_empty()
    }

    pub fn reachable(&self) -> HashSet<BeatId> {
        let mut seen = HashSet::new();
        let mut stack: Vec<BeatId> = self.openings.clone();
        stack.extend(self.root.iter().cloned());
        while let Some(id) = stack.pop() {
            if !seen.insert(id.clone()) {
                continue;
            }
            if let Some(b) = self.beats.get(&id) {
                for exit in 0..b.next.exits() {
                    stack.extend(self.versions(&id, exit).iter().cloned());
                }
            }
        }
        seen
    }

    /// Records that rebuild this graph (for compaction and export). With `drop_pending`,
    /// pending beats, edges into them and media only they use are left out.
    pub fn records(&self, drop_pending: bool) -> Vec<Record> {
        let keep: HashSet<BeatId> = self
            .reachable()
            .into_iter()
            .filter(|id| !drop_pending || self.beats.get(id).is_some_and(|b| !b.pending))
            .collect();
        let mut out: Vec<Record> = vec![Record::Kind { kind: self.kind() }];
        if self.finished {
            out.push(Record::Finished { on: true });
        }
        out.extend(self.requests.iter().cloned().map(Record::Request));
        out.extend(self.settings.iter().cloned().map(Record::Settings));
        out.extend(self.prompts.iter().cloned().map(Record::Prompt));
        out.extend(self.objects.iter().cloned().map(Record::Object));
        if !self.retired.is_empty() {
            let mut revs: Vec<RevId> = self.retired.iter().cloned().collect();
            revs.sort();
            out.push(Record::Retire { revs });
        }
        let used = self.used_media(&keep);
        let mut media: Vec<&Media> = self
            .media
            .values()
            .filter(|m| used.contains(&m.id) || !drop_pending)
            .collect();
        media.sort_by_key(|m| m.at);
        out.extend(media.into_iter().cloned().map(Record::Media));
        out.extend(self.songs.iter().cloned().map(Record::Song));
        // (An export carries no chats: they're the reader's own.)
        if !drop_pending {
            let c = &self.chats;
            out.extend(c.starts.values().cloned().map(Record::Chat));
            out.extend(c.states.values().cloned().map(Record::ChatState));
            let mut turns: Vec<&crate::chat::ChatTurn> = c.turns.values().collect();
            // Turns beside each other stay oldest first.
            turns.sort_by(|a, b| (a.at, &a.id).cmp(&(b.at, &b.id)));
            out.extend(turns.into_iter().cloned().map(Record::ChatTurn));
            out.extend(c.memories.values().cloned().map(Record::ChatMemory));
        }
        let mut beats: Vec<&Beat> = keep.iter().filter_map(|id| self.beats.get(id)).collect();
        beats.sort_by_key(|b| b.at);
        out.extend(beats.into_iter().cloned().map(Record::Beat));
        let mut edges: Vec<Edge> = Vec::new();
        for ((from, epoch, exit), tos) in &self.edges {
            let opening = from.is_empty();
            if !opening
                && (!keep.contains(from) || self.beats.get(from).map(|b| b.epoch) != Some(*epoch))
            {
                continue;
            }
            for to in tos.iter().filter(|t| keep.contains(*t)) {
                edges.push(Edge {
                    from: from.clone(),
                    epoch: *epoch,
                    exit: *exit,
                    to: to.clone(),
                });
            }
        }
        // Stable: an exit's versions stay oldest first (the newest is the one followed).
        edges.sort_by(|a, b| (&a.from, a.exit).cmp(&(&b.from, b.exit)));
        out.extend(edges.into_iter().map(Record::Edge));
        out
    }

    /// Media referenced by setup (object refs) or by the given beats, plus their refs.
    pub fn used_media(&self, beats: &HashSet<BeatId>) -> HashSet<MediaId> {
        let mut used: HashSet<MediaId> = HashSet::new();
        for o in &self.objects {
            used.extend(o.refs.iter().map(|r| r.media.clone()));
            used.extend(o.clips().cloned());
        }
        for id in beats {
            if let Some(b) = self.beats.get(id) {
                match &b.show {
                    Show::Reuse { media } | Show::New { media } => {
                        used.insert(media.clone());
                    }
                    Show::Keep => {}
                }
                used.extend(b.audio().cloned());
            }
        }
        // A station's songs, its requests' reference tracks, and its own.
        used.extend(self.songs.iter().map(|s| s.media.clone()));
        used.extend(self.requests.iter().filter_map(|r| r.reference.clone()));
        used.extend(
            self.settings
                .iter()
                .filter_map(|s| s.settings.radio.station_reference.clone()),
        );
        // Media requested by kept beats even if not shown (e.g. a video still rendering).
        for m in self.media.values() {
            if m.beat.as_ref().is_some_and(|b| beats.contains(b)) {
                used.insert(m.id.clone());
            }
        }
        used
    }
}

fn upsert<T>(v: &mut Vec<T>, item: T, same: impl Fn(&T, &T) -> bool) {
    if let Some(slot) = v.iter_mut().find(|x| same(x, &item)) {
        *slot = item;
    } else {
        v.push(item);
    }
}

/// One step of a path: a beat, and (except at the end) the exit taken out of it and the
/// version it led to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hop {
    pub beat: BeatId,
    #[serde(default)]
    pub exit: Option<usize>,
}

/// A position: the path from the opening beat to the current one.
pub type Path = Vec<Hop>;

/// Depth of each beat on a path.
fn depths(path: &[Hop]) -> HashMap<&str, usize> {
    path.iter()
        .enumerate()
        .map(|(i, h)| (h.beat.as_str(), i))
        .collect()
}

/// Revision resolution for one path. `target` is the beat being generated, if it already
/// exists (a re-run): `Here` prompts anchored at it apply.
pub struct Resolver<'a> {
    graph: &'a Graph,
    depth: HashMap<&'a str, usize>,
    target: Option<&'a str>,
    /// The last beat on the path (the one the beat being resolved for comes after).
    last: Option<&'a str>,
}

impl<'a> Resolver<'a> {
    pub fn new(graph: &'a Graph, path: &'a [Hop], target: Option<&'a str>) -> Self {
        Self {
            graph,
            depth: depths(path),
            target,
            last: path.last().map(|h| h.beat.as_str()),
        }
    }

    /// Rank of an anchor for this path, or `None` if it doesn't apply.
    fn rank(&self, anchor: &Anchor, scope: Scope) -> Option<i64> {
        match (anchor, scope) {
            (None, _) => Some(-1),
            (Some(a), Scope::Here) => (self.target == Some(a.as_str())).then_some(i64::MAX),
            (Some(a), Scope::Next) => (self.last == Some(a.as_str())).then_some(i64::MAX - 2),
            (Some(a), Scope::FromHere) => {
                if self.target == Some(a.as_str()) {
                    return Some(i64::MAX - 1);
                }
                self.depth.get(a.as_str()).map(|d| *d as i64)
            }
        }
    }

    fn pick<T>(
        &self,
        items: impl Iterator<Item = &'a T>,
        anchor: impl Fn(&T) -> (&Anchor, Scope, &RevId, u64),
    ) -> Option<&'a T>
    where
        T: 'a,
    {
        items
            .filter(|x| !self.graph.retired.contains(anchor(x).2))
            .filter_map(|x| {
                let (a, s, _, at) = anchor(x);
                self.rank(a, s).map(|r| (r, at, x))
            })
            .max_by_key(|(r, at, _)| (*r, *at))
            .map(|(_, _, x)| x)
    }

    pub fn prompt(&self, id: &str) -> Option<&'a PromptRev> {
        self.pick(self.graph.prompts.iter().filter(|p| p.id == id), |p| {
            (&p.anchor, p.scope, &p.rev, p.at)
        })
    }

    /// Every prompt id in effect, resolved.
    pub fn prompts(&self) -> Vec<&'a PromptRev> {
        let mut ids: Vec<&str> = self.graph.prompts.iter().map(|p| p.id.as_str()).collect();
        ids.sort();
        ids.dedup();
        ids.into_iter()
            .filter_map(|id| self.prompt(id))
            .filter(|p| !p.text.trim().is_empty())
            .collect()
    }

    pub fn objects(&self) -> Vec<&'a ObjectRev> {
        // In the order they were added (each one's first revision), not by id.
        let mut first: HashMap<&str, u64> = HashMap::new();
        for o in &self.graph.objects {
            let at = first.entry(o.id.as_str()).or_insert(o.at);
            *at = (*at).min(o.at);
        }
        let mut ids: Vec<(u64, &str)> = first.into_iter().map(|(id, at)| (at, id)).collect();
        ids.sort();
        ids.into_iter()
            .map(|(_, id)| id)
            .filter_map(|id| {
                self.pick(self.graph.objects.iter().filter(|o| o.id == id), |o| {
                    (&o.anchor, Scope::FromHere, &o.rev, o.at)
                })
            })
            .filter(|o| !o.removed)
            .collect()
    }

    pub fn settings(&self) -> Settings {
        self.pick(self.graph.settings.iter(), |s| {
            (&s.anchor, Scope::FromHere, &s.rev, s.at)
        })
        .map(|s| s.settings.clone())
        .unwrap_or_default()
    }

    /// Revision ids in effect (recorded on generated beats, compared for staleness).
    pub fn used(&self) -> Vec<RevId> {
        // A picture direction doesn't change what's written (it's added to pictures as
        // they're made), so beats written ahead aren't rewritten for it. A movie's
        // storyteller never sees the story's picture guide either.
        let movie = self.graph.kind() == Kind::Movie;
        let mut out: Vec<RevId> = self
            .prompts()
            .iter()
            .filter(|p| p.id != PICTURE_PROMPT && !(movie && p.id == MEDIA_PROMPT))
            .map(|p| p.rev.clone())
            .collect();
        out.extend(self.objects().iter().map(|o| o.rev.clone()));
        if let Some(s) = self.pick(self.graph.settings.iter(), |s| {
            (&s.anchor, Scope::FromHere, &s.rev, s.at)
        }) {
            out.push(s.rev.clone());
        }
        out.sort();
        out
    }
}

/// LLM state at the end of a path.
pub fn state_at(graph: &Graph, path: &[Hop]) -> BTreeMap<String, String> {
    let mut state = BTreeMap::new();
    for h in path {
        if let Some(b) = graph.beats.get(&h.beat) {
            for k in &b.state.clear {
                state.remove(k);
            }
            for (k, v) in &b.state.set {
                state.insert(k.clone(), v.clone());
            }
        }
    }
    state
}

/// A name's words, lowercased, without titles ("Dr.", "Captain") or punctuation.
pub fn name_words(name: &str) -> Vec<String> {
    const TITLES: [&str; 14] = [
        "mr",
        "mrs",
        "ms",
        "miss",
        "dr",
        "doctor",
        "sir",
        "lady",
        "lord",
        "captain",
        "capt",
        "professor",
        "prof",
        "the",
    ];
    let words: Vec<String> = name
        .split(|c: char| !c.is_alphanumeric() && c != '\'' && c != '-')
        .filter(|w| !w.is_empty())
        .map(|w| w.to_lowercase().trim_end_matches("'s").to_string())
        .filter(|w| !w.is_empty())
        .collect();
    let kept: Vec<String> = words
        .iter()
        .filter(|w| !TITLES.contains(&w.as_str()))
        .cloned()
        .collect();
    // A name that is only a title ("Captain") stays as it is.
    if kept.is_empty() { words } else { kept }
}

/// Do two names mean the same one ("Mara" and "Mara Voss")? All the words of one are in
/// the other.
pub fn same_name(a: &str, b: &str) -> bool {
    let (a, b) = (name_words(a), name_words(b));
    !a.is_empty()
        && !b.is_empty()
        && (a.iter().all(|w| b.contains(w)) || b.iter().all(|w| a.contains(w)))
}

/// The state sheet at the end of a path: who or what -> attribute -> value. A name
/// written two ways ("Mara", "Mara Voss") is one entry, under the name it was first
/// written with. Notes from before the sheet (flat keys) are under "notes".
pub fn sheet_at(graph: &Graph, path: &[Hop]) -> Sheet {
    sheet_fold(graph, path, false)
}

/// The state sheet as the storyteller is shown it: what was last written in an earlier
/// scene says so ("out of breath [from scene \"The Chase\"]"), so it can tell what may
/// no longer hold (2026-12-01: a sheet only knew the latest value, not how old it was).
pub fn sheet_dated(graph: &Graph, path: &[Hop]) -> Sheet {
    sheet_fold(graph, path, true)
}

/// Write a beat's changes on the sheet. Which attributes got a value (whose, which).
pub fn write_on(sheet: &mut Sheet, changes: &Sheet) -> Vec<(String, String)> {
    let mut written = vec![];
    for (who, attrs) in changes {
        let key = sheet
            .keys()
            .find(|k| k.eq_ignore_ascii_case(who) || same_name(k, who))
            .cloned()
            .unwrap_or_else(|| who.trim().to_string());
        if key.is_empty() {
            continue;
        }
        let e = sheet.entry(key.clone()).or_default();
        for (a, v) in attrs {
            // Only words name an attribute ("#unknown" came back once).
            let a = a
                .trim()
                .trim_start_matches(|c: char| !c.is_alphanumeric())
                .to_lowercase();
            if v.trim().is_empty() {
                e.remove(&a);
            } else if !a.is_empty() {
                written.push((key.clone(), a.clone()));
                e.insert(a, v.trim().to_string());
            }
        }
        if e.is_empty() {
            sheet.remove(&key);
        }
    }
    written
}

fn sheet_fold(graph: &Graph, path: &[Hop], dated: bool) -> Sheet {
    let mut out = Sheet::new();
    // Where each value was last written (its index on the path).
    let mut at: HashMap<(String, String), usize> = HashMap::new();
    let flat = state_at(graph, path);
    if !flat.is_empty() {
        out.insert("notes".into(), flat);
    }
    for (i, h) in path.iter().enumerate() {
        let Some(b) = graph.beats.get(&h.beat) else {
            continue;
        };
        for written in write_on(&mut out, &b.sheet) {
            at.insert(written, i);
        }
    }
    if dated && let Some(now) = scene_start(graph, path) {
        for (who, attrs) in out.iter_mut() {
            for (a, v) in attrs.iter_mut() {
                let Some(&i) = at.get(&(who.clone(), a.clone())) else {
                    continue;
                };
                if i >= now {
                    continue;
                }
                let title = scene_start(graph, &path[..=i])
                    .and_then(|s| graph.beats.get(&path[s].beat))
                    .and_then(|b| {
                        b.scene
                            .as_ref()
                            .map(|p| p.title.trim().to_string())
                            .or_else(|| b.label.clone())
                    })
                    .unwrap_or_default();
                v.push_str(&format!(" [from scene \"{title}\"]"));
            }
        }
    }
    out
}

/// How one is right now, from the sheet ("hair: black bob; wearing: red coat"): their
/// entry, and older flat notes that name them. For picture prompts.
pub fn now_of(sheet: &Sheet, name: &str) -> Vec<String> {
    let mut out: Vec<String> = sheet
        .iter()
        .filter(|(k, _)| {
            k.as_str() != "notes" && (k.eq_ignore_ascii_case(name) || same_name(k, name))
        })
        .flat_map(|(_, a)| a.iter().map(|(k, v)| format!("{k}: {v}")))
        .collect();
    let n = name.to_lowercase();
    if let Some(notes) = sheet.get("notes")
        && !n.is_empty()
    {
        out.extend(
            notes
                .iter()
                .filter(|(k, v)| k.to_lowercase().contains(&n) || v.to_lowercase().contains(&n))
                .map(|(k, v)| format!("{k}: {v}")),
        );
    }
    out
}

/// Where the current scene starts on a path: the last beat that opened one (a plan, or a
/// scene label from before plans). None: no scene opened yet.
pub fn scene_start(graph: &Graph, path: &[Hop]) -> Option<usize> {
    path.iter().rposition(|h| {
        graph
            .beats
            .get(&h.beat)
            .is_some_and(|b| b.scene.is_some() || b.label.is_some())
    })
}

/// The media on screen at the end of a path: the last beat that showed something.
/// Media is settled once it's done, or failed (the previous picture then stays up).
pub fn media_settled(graph: &Graph, id: &str) -> bool {
    graph
        .media
        .get(id)
        .is_none_or(|m| m.status != MediaStatus::Requested)
}

/// Can this beat go on screen: is what it shows painted, and what it says and plays made?
pub fn screen_ready(graph: &Graph, b: &Beat) -> bool {
    let shown = match &b.show {
        Show::Keep => true,
        Show::Reuse { media } | Show::New { media } => media_settled(graph, media),
    };
    shown && b.audio().all(|m| media_settled(graph, m))
}

/// Is this beat's picture made, but some of its voices or sounds not yet?
pub fn sound_pending(graph: &Graph, b: &Beat) -> bool {
    b.audio().any(|m| !media_settled(graph, m))
}

/// The background sound playing at the end of `path`: the last loop started in this
/// scene (a beat with a scene label starts a new scene, and silence unless it starts a
/// loop itself). One that failed to be made never played.
pub fn ambience_at<'a>(graph: &'a Graph, path: &[Hop]) -> Option<&'a Media> {
    for h in path.iter().rev() {
        let b = graph.beats.get(&h.beat)?;
        if let Some(c) = b.sounds.iter().rev().find(|c| c.looped) {
            return graph
                .media
                .get(&c.media)
                .filter(|m| m.status == MediaStatus::Ready);
        }
        if b.label.is_some() {
            return None;
        }
    }
    None
}

/// What's on screen at the end of `path`: the last picture or video a beat put up. One
/// that failed to be made never showed, so the one before it is still up.
pub fn showing_at<'a>(graph: &'a Graph, path: &[Hop]) -> Option<&'a Media> {
    path.iter().rev().find_map(|h| {
        let b = graph.beats.get(&h.beat)?;
        match &b.show {
            Show::Keep => None,
            Show::Reuse { media } | Show::New { media } => graph
                .media
                .get(media)
                .filter(|m| m.status != MediaStatus::Failed),
        }
    })
}

/// Beats the screen has stayed the same at the end of `path`: since a beat last put up a
/// different picture or video (a failed one doesn't count: it never showed). The whole
/// path if nothing ever showed.
pub fn screen_age(graph: &Graph, path: &[Hop]) -> usize {
    let mut prev: Option<&str> = None;
    let mut age = 0;
    // Walk forward: a beat that shows what was already up doesn't change the screen.
    for h in path {
        let shown = graph.beats.get(&h.beat).and_then(|b| match &b.show {
            Show::Keep => None,
            Show::Reuse { media } | Show::New { media } => graph
                .media
                .get(media)
                .filter(|m| m.status != MediaStatus::Failed)
                .map(|m| m.id.as_str()),
        });
        match shown {
            Some(m) if prev != Some(m) => {
                prev = Some(m);
                age = 0;
            }
            _ => age += 1,
        }
    }
    if prev.is_none() { path.len() } else { age }
}

/// Where an earlier pick decides how `path`'s last beat goes on: the exit it takes. (Come
/// here without that choice behind it: the way it was written on.) None: any other beat.
pub fn decided_exit(graph: &Graph, path: &[Hop]) -> Option<usize> {
    let last = graph.beats.get(&path.last()?.beat)?;
    let Next::Depends { on, ways, .. } = &last.next else {
        return None;
    };
    let picked = |p: &[Hop]| {
        p.iter()
            .rev()
            .find(|h| &h.beat == on)
            .and_then(|h| h.exit)
            .filter(|e| *e < ways.len())
    };
    Some(
        picked(path)
            .or_else(|| picked(&first_written(graph, &last.id)?))
            .unwrap_or(0),
    )
}

/// A way to `path`'s last beat for a reader whose earlier pick takes `exit` there (`path`
/// itself, if it does): what that way is written from. None: nobody can come here with
/// that pick (it went its own way for good, or its way isn't written this far yet).
pub fn way_with_pick(graph: &Graph, path: &[Hop], exit: usize) -> Option<Path> {
    if decided_exit(graph, path)? == exit {
        return Some(path.to_vec());
    }
    let last = &path.last()?.beat;
    // (What came before the choice can matter too: the way it was written is tried as well.)
    other_pick(graph, path, last, exit).or_else(|| {
        let own = origin_path(graph, last)?;
        if decided_exit(graph, &own) == Some(exit) {
            return Some(own);
        }
        other_pick(graph, &own, last, exit)
    })
}

/// `from`, with `exit` picked at the choice that decides how `here` goes on, and on to `here`.
fn other_pick(graph: &Graph, from: &[Hop], here: &str, exit: usize) -> Option<Path> {
    // Ways meet again soon, so this ends early (only against a very long way of its own).
    const FAR: usize = 2000;
    let Next::Depends { on, .. } = &graph.beats.get(here)?.next else {
        return None;
    };
    let at = from.iter().rposition(|h| &h.beat == on)?;
    if let Next::Choices { choices, .. } = &graph.beats.get(on)?.next
        && choices.get(exit).is_none_or(|c| c.lasting == Some(true))
    {
        return None;
    }
    let mut start = from[..=at].to_vec();
    start[at].exit = Some(exit);
    let mut queue = std::collections::VecDeque::from([start]);
    let mut seen: HashSet<BeatId> = HashSet::new();
    while let Some(p) = queue.pop_front() {
        let last = p.last()?;
        for to in graph.versions(&last.beat, last.exit?) {
            let mut next = p.clone();
            next.push(Hop {
                beat: to.clone(),
                exit: None,
            });
            if to == here {
                return Some(next);
            }
            if seen.len() >= FAR || !seen.insert(to.clone()) {
                continue;
            }
            let Some(b) = graph.beats.get(to) else {
                continue;
            };
            let own = decided_exit(graph, &next);
            for x in (0..b.next.exits()).filter(|x| own.is_none_or(|o| o == *x)) {
                let mut way = next.clone();
                way.last_mut()?.exit = Some(x);
                queue.push_back(way);
            }
        }
    }
    None
}

/// Does `path` keep to what was picked on it, wherever an earlier pick decides the way?
pub fn keeps_to_picks(graph: &Graph, path: &[Hop]) -> bool {
    path.iter().enumerate().all(|(i, h)| {
        h.exit
            .is_none_or(|x| decided_exit(graph, &path[..=i]).is_none_or(|d| d == x))
    })
}

/// A choice (or an earlier pick mattering again) whose ways haven't met yet.
#[derive(Clone, Debug, PartialEq)]
pub struct Fork {
    pub beat: BeatId,
    /// The exit taken there.
    pub exit: usize,
    /// What this way was to bring, as planned when it opened.
    pub way: String,
    /// What the story goes on to once this way has played out.
    pub meets: String,
}

/// The ways `path` is still on, outermost first, and the choices behind it whose ways have
/// met (so everyone on this road made one of their picks).
pub fn forks(graph: &Graph, path: &[Hop]) -> (Vec<Fork>, Vec<Fork>) {
    let mut open: Vec<Fork> = vec![];
    let mut met: Vec<(usize, Fork)> = vec![];
    // Its ways met: a choice made inside one of them is behind only some of the readers.
    fn close(open: &mut Vec<Fork>, met: &mut Vec<(usize, Fork)>, at: usize) {
        if let Some(f) = open.get(at).cloned() {
            met.retain(|(level, _)| *level <= at);
            met.push((at, f));
            open.truncate(at);
        }
    }
    for h in path {
        let Some(b) = graph.beats.get(&h.beat) else {
            continue;
        };
        // (A scene's end alone doesn't close them: a way may have a scene of its own.)
        if let Some(i) = b
            .back
            .as_ref()
            .and_then(|f| open.iter().position(|o| &o.beat == f))
        {
            close(&mut open, &mut met, i);
        }
        // An ending gone on from: a story of its own from there.
        if b.kept_going {
            open.clear();
        }
        let Some(exit) = h.exit else { continue };
        let mut way = String::new();
        let meets = match &b.next {
            Next::Choices { choices, meets } => {
                way = choices
                    .get(exit)
                    .and_then(|c| c.way.clone())
                    .unwrap_or_default();
                // Gone its own way for good: there's nothing to come back to.
                if choices.get(exit).is_some_and(|c| c.lasting == Some(true)) {
                    open.clear();
                    continue;
                }
                meets.as_ref()
            }
            Next::Depends { meets, so, .. } => {
                way = so.get(exit).cloned().unwrap_or_default();
                Some(meets)
            }
            _ => None,
        };
        if let Some(m) = meets {
            open.push(Fork {
                beat: b.id.clone(),
                exit,
                way: way.trim().to_string(),
                meets: m.trim().to_string(),
            });
        }
    }
    let met = met
        .into_iter()
        .map(|(_, f)| f)
        .filter(|f| matches!(graph.beats[&f.beat].next, Next::Choices { .. }))
        .collect();
    (open, met)
}

/// The way out of the choice at `fork` as `path` took it, up to where the ways met (or as
/// far as it has come).
pub fn way_taken<'a>(graph: &Graph, path: &'a [Hop], fork: &str) -> &'a [Hop] {
    let Some(at) = path.iter().rposition(|h| h.beat == fork) else {
        return &[];
    };
    let way = &path[at + 1..];
    let ends = way.iter().position(|h| {
        graph
            .beats
            .get(&h.beat)
            .is_some_and(|b| b.back.as_deref() == Some(fork))
    });
    &way[..ends.map_or(way.len(), |i| i + 1)]
}

/// `path` without the ways that have met again: what everyone who comes this way has
/// read, and what the storyteller goes on from. (Shown one of the ways, it wrote what only
/// that one had brought into the beats all share, told not to or not: 2026-12-22.)
pub fn road(graph: &Graph, path: &[Hop]) -> Path {
    let mut out: Path = vec![];
    for h in path {
        out.push(h.clone());
        if let Some(f) = graph.beats.get(&h.beat).and_then(|b| b.back.as_ref())
            && let Some(at) = out.iter().rposition(|o| &o.beat == f)
        {
            out.truncate(at + 1);
        }
    }
    out
}

/// The beat where the ways out of `fork` meet, once one of them has been written that far
/// (`me`: the beat asking, left out).
pub fn meeting(graph: &Graph, fork: &str, me: &str) -> Option<BeatId> {
    graph
        .beats
        .values()
        .filter(|b| b.back.as_deref() == Some(fork) && b.id != me)
        .filter(|b| first_written(graph, &b.id).is_some_and(|o| validate_path(graph, &o)))
        .filter_map(|b| graph.follow(&b.id, 0, None))
        // (Never one that leads back to it: the story doesn't loop.)
        .filter(|b| b.id != me && !graph.reaches_any(&b.id, &HashSet::from([me])))
        .min_by_key(|b| (b.at, b.id.clone()))
        .map(|b| b.id.clone())
}

/// Is a beat stale for this path (generated under revisions no longer in effect)?
pub fn is_stale(graph: &Graph, path: &[Hop]) -> bool {
    let Some(last) = path.last() else {
        return false;
    };
    let Some(beat) = graph.beats.get(&last.beat) else {
        return false;
    };
    // Judged by the way it was first written (its origin), whichever way it's reached: a
    // beat two ways lead to, each with its own "from here" setup, was otherwise out of
    // date for one way after every rewrite for the other, and was rewritten forever
    // (2026-11-22 e2e: ~30 rewrites a second, a reader's own choice never written).
    let own = origin_path(graph, &beat.id);
    let path = own.as_deref().unwrap_or(path);
    let parent = &path[..path.len() - 1];
    text_revs(graph, &Resolver::new(graph, parent, Some(&beat.id)).used())
        != text_revs(graph, &beat.used)
}

/// The way a beat was first written: back through the beats it was written after, to an
/// opening. None: a beat on the way back is missing. (Where an earlier pick decided the way
/// to it, the road there was first written by someone who may have picked otherwise: it's
/// the road of one who picked this.)
pub fn origin_path(graph: &Graph, beat: &str) -> Option<Vec<Hop>> {
    let mut path = first_written(graph, beat)?;
    let mut i = 0;
    while i < path.len() {
        let (here, exit) = (path[i].beat.clone(), path[i].exit);
        if let Some(x) = exit
            && decided_exit(graph, &path[..=i]).is_some_and(|d| d != x)
            && let Some(mut own) = other_pick(graph, &path[..=i], &here, x)
        {
            own.last_mut()?.exit = exit;
            let rest = path.split_off(i + 1);
            i = own.len() - 1;
            path = own;
            path.extend(rest);
        }
        i += 1;
    }
    Some(path)
}

/// Back from `beat` to an opening, each beat after the one it was written after.
fn first_written(graph: &Graph, beat: &str) -> Option<Vec<Hop>> {
    let mut path = vec![Hop {
        beat: beat.to_string(),
        exit: None,
    }];
    let mut cur = graph.beats.get(beat)?;
    while let Some((from, _, exit)) = &cur.origin {
        if path.len() > 100_000 || path.iter().any(|h| &h.beat == from) {
            return None;
        }
        path.push(Hop {
            beat: from.clone(),
            exit: Some(*exit),
        });
        cur = graph.beats.get(from)?;
    }
    path.reverse();
    Some(path)
}

/// The revisions in `used` that can change what a beat says: pictures-only ones (the
/// style, the picture steer, a settings change that only touches pictures: shape,
/// size, picture and video models) are left out, so they repaint pictures but don't
/// send written text round again (2026-11-21 alpha: switching to portrait just before
/// Start rewrote the opening, 26 s).
fn text_revs(graph: &Graph, used: &[RevId]) -> Vec<String> {
    // What the storyteller is told or held to by the settings.
    let key = |t: &Settings| {
        // The choice limit only when changed: added later, and a story's written text
        // shouldn't all go stale because the key got longer.
        let choice_max = if t.story.choice_max == default_choice_max() {
            String::new()
        } else {
            format!(":choices{}", t.story.choice_max)
        };
        format!(
            "settings:{}:{}:{}:{}:{}:{}:{}{}",
            t.text_model,
            t.story.think,
            t.story.video,
            t.story.picture_gap,
            t.story.picture_max,
            t.story.min_beats,
            t.story.own_choices,
            choice_max
        )
    };
    let mut settings = None;
    let mut out: Vec<String> = used
        .iter()
        .filter_map(|r| {
            if let Some(p) = graph.prompts.iter().find(|p| &p.rev == r) {
                return (p.id != STYLE_PROMPT && p.id != PICTURE_PROMPT).then(|| r.clone());
            }
            if let Some(s) = graph.settings.iter().find(|s| &s.rev == r) {
                settings = Some(key(&s.settings));
                return None;
            }
            // An object by what the storyteller is told of it: a change to its voice
            // alone (clips made, a delivery added) doesn't send written text round again.
            if let Some(o) = graph.objects.iter().find(|o| &o.rev == r) {
                let refs: Vec<String> = o
                    .refs
                    .iter()
                    .map(|x| format!("{}|{}|{}", x.media, x.caption, x.use_for))
                    .collect();
                return Some(format!(
                    "object:{}:{}:{}:{}:{}:{}",
                    o.id,
                    o.name,
                    o.description,
                    o.removed,
                    refs.join(","),
                    o.talks
                ));
            }
            Some(r.clone())
        })
        .collect();
    // No settings saved yet means the defaults: the same as saving them unchanged.
    out.push(settings.unwrap_or_else(|| key(&Settings::default())));
    out.sort();
    out
}

/// Check a path against the graph: every step follows a current exit.
/// How many of `path`'s first hops are still there (each reached from the one before):
/// the rest was deleted.
pub fn intact_len(graph: &Graph, path: &[Hop]) -> usize {
    let Some(first) = path.first() else {
        return 0;
    };
    if graph.root.as_deref() != Some(first.beat.as_str()) && !graph.openings.contains(&first.beat) {
        return 0;
    }
    1 + path
        .windows(2)
        .take_while(|w| {
            w[0].exit
                .is_some_and(|exit| graph.versions(&w[0].beat, exit).contains(&w[1].beat))
        })
        .count()
}

pub fn validate_path(graph: &Graph, path: &[Hop]) -> bool {
    let Some(first) = path.first() else {
        return true;
    };
    if graph.root.as_deref() != Some(first.beat.as_str()) && !graph.openings.contains(&first.beat) {
        return false;
    }
    path.windows(2).all(|w| {
        let Some(exit) = w[0].exit else {
            return false;
        };
        graph.versions(&w[0].beat, exit).contains(&w[1].beat)
    })
}

#[cfg(test)]
mod tests {
    /// Saved before kinds were fixed, a movie was a story with `movie` switched on: it
    /// reads as a movie, and keeps being one once its records are written again.
    #[test]
    fn a_movie_saved_as_a_switched_story_is_a_movie() {
        let old: Record = serde_json::from_str(
            r#"{"t":"settings","rev":"s0","anchor":null,"at":0,"settings":{"text_model":"t","image_model":"i","image_edit_model":"i","video_model":"v","video_ref_model":"v","width":832,"height":480,"video":true,"movie":true,"take_clips":3}}"#,
        )
        .unwrap();
        let mut g = Graph::default();
        g.apply(old);
        assert_eq!(g.kind(), Kind::Movie);
        assert_eq!(g.settings[0].settings.movie.take_clips, 3);
        assert_eq!(g.settings[0].settings.story.video_model, "v");
        // Written again (compacted, exported): the kind is kept as a record of its own.
        let again: Vec<String> = g
            .records(false)
            .iter()
            .map(|r| serde_json::to_string(r).unwrap())
            .collect();
        assert!(again.iter().all(|r| !r.contains(r#""movie":true"#)));
        let mut g2 = Graph::default();
        for r in again {
            g2.apply(serde_json::from_str(&r).unwrap());
        }
        assert_eq!(g2.kind(), Kind::Movie);
        // Fixed once made: a later kind changes nothing.
        g2.apply(Record::Kind { kind: Kind::Story });
        assert_eq!(g2.kind(), Kind::Movie);
        // Nothing said: a story.
        assert_eq!(Graph::default().kind(), Kind::Story);
    }

    #[test]
    fn videos_are_the_pictures_size_unless_set() {
        let s = |w, h| Settings {
            width: w,
            height: h,
            ..Default::default()
        };
        assert_eq!(s(576, 1024).size_for(MediaKind::Video), (576, 1024));
        assert_eq!(s(576, 1024).size_for(MediaKind::Image), (576, 1024));
        let set = Settings {
            video_size: Some((480, 832)),
            ..s(576, 1024)
        };
        assert_eq!(set.size_for(MediaKind::Video), (480, 832));
        assert_eq!(set.size_for(MediaKind::Image), (576, 1024));
    }

    use super::*;

    fn beat(id: &str, origin: Option<(&str, usize)>, next: Next) -> Beat {
        Beat {
            id: id.into(),
            origin: origin.map(|(b, e)| (b.into(), 0, e)),
            epoch: 0,
            lines: vec![Line {
                speaker: None,
                text: id.into(),
                tone: None,
            }],
            show: Show::Keep,
            state: StateOps::default(),
            summary: None,
            label: None,
            next,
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
            sheet: Sheet::new(),
        }
    }

    fn edge(from: &str, exit: usize, to: &str) -> Record {
        Record::Edge(Edge {
            from: from.into(),
            epoch: 0,
            exit,
            to: to.into(),
        })
    }

    fn prompt(rev: &str, anchor: Option<&str>, scope: Scope, at: u64) -> Record {
        Record::Prompt(PromptRev {
            id: STORY_PROMPT.into(),
            rev: rev.into(),
            anchor: anchor.map(Into::into),
            scope,
            text: rev.into(),
            at,
        })
    }

    /// One road: the ways out of a choice meet again, what was picked inside one of them is
    /// behind only some readers, and an earlier pick decides a later way without asking.
    #[test]
    fn ways_meet_and_an_earlier_pick_decides_a_later_way() {
        let ask = |labels: &[&str], meets: &str| Next::Choices {
            choices: labels
                .iter()
                .map(|l| Choice {
                    own: false,
                    label: l.to_string(),
                    likely: None,
                    lasting: (*l == "leave").then_some(true),
                    way: None,
                    leaves: None,
                })
                .collect(),
            meets: Some(meets.into()),
        };
        let mut g = Graph::default();
        // r asks: office (a, where x asks again; its ways meet at y), hull (b), leave (z).
        // a's way and b's meet at m; there, d: the first pick matters again.
        g.apply(Record::Beat(beat(
            "r",
            None,
            ask(&["office", "hull", "leave"], "bell"),
        )));
        g.apply(Record::Beat(beat(
            "a",
            Some(("r", 0)),
            ask(&["sit", "stand"], "tea"),
        )));
        let back = |id: &str, from: (&str, usize), to: &str| Beat {
            back: Some(to.into()),
            ..beat(id, Some(from), Next::Continue)
        };
        g.apply(Record::Beat(back("x", ("a", 1), "a")));
        g.apply(Record::Beat(back("y", ("x", 0), "r")));
        g.apply(Record::Beat(back("b", ("r", 1), "r")));
        g.apply(Record::Beat(beat("z", Some(("r", 2)), Next::Continue)));
        g.apply(Record::Beat(beat(
            "m",
            Some(("y", 0)),
            Next::Depends {
                on: "r".into(),
                ways: vec!["office".into(), "hull".into(), "leave".into()],
                meets: "ship".into(),
                so: vec!["Ruth remembers it".into()],
            },
        )));
        g.apply(Record::Beat(back("e", ("m", 1), "m")));
        for (f, x, t) in [
            ("r", 0, "a"),
            ("r", 1, "b"),
            ("r", 2, "z"),
            ("a", 1, "x"),
            ("x", 0, "y"),
            ("y", 0, "m"),
        ] {
            g.apply(edge(f, x, t));
        }
        let path = |p: &[(&str, usize)]| -> Vec<Hop> {
            p.iter()
                .map(|(b, e)| Hop {
                    beat: b.to_string(),
                    exit: Some(*e),
                })
                .collect()
        };
        let ids = |f: Vec<Fork>| f.into_iter().map(|f| f.beat).collect::<Vec<_>>();
        // On a way out of a way: both open, innermost last.
        let deep = path(&[("r", 0), ("a", 1)]);
        let (open, met) = forks(&g, &deep);
        assert_eq!(
            (ids(open), ids(met)),
            (vec!["r".into(), "a".into()], vec![])
        );
        // The inner ways met: its pick may matter to all who are here.
        let deep = path(&[("r", 0), ("a", 1), ("x", 0)]);
        let (open, met) = forks(&g, &deep);
        assert_eq!(
            (ids(open), ids(met)),
            (vec!["r".to_string()], vec!["a".to_string()])
        );
        // The outer met too: only that one is behind everyone here.
        let all = path(&[("r", 0), ("a", 1), ("x", 0), ("y", 0)]);
        let (open, met) = forks(&g, &all);
        assert_eq!((ids(open), ids(met)), (vec![], vec!["r".to_string()]));
        // Everyone here has read the choice and what follows the ways, none of the ways.
        assert_eq!(road(&g, &all), path(&[("r", 0)]));
        assert_eq!(way_taken(&g, &all, "r"), &all[1..]);
        assert_eq!(way_taken(&g, &all, "a"), &all[2..3]);
        assert_eq!(road(&g, &all[..2]), all[..2]);
        // Gone its own way for good: nothing to come back to.
        assert_eq!(forks(&g, &path(&[("r", 2), ("z", 0)])), (vec![], vec![]));
        // b's way comes to where a's went on.
        assert_eq!(meeting(&g, "r", "b"), Some("m".into()));
        g.apply(edge("b", 0, "m"));
        // At m each goes on by the first pick, and nobody is asked.
        let via_a = path(&[("r", 0), ("a", 1), ("x", 0), ("y", 0), ("m", 0)]);
        let via_b = path(&[("r", 1), ("b", 0), ("m", 1)]);
        assert_eq!(decided_exit(&g, &via_a), Some(0));
        assert_eq!(decided_exit(&g, &via_b), Some(1));
        assert_eq!(decided_exit(&g, &via_b[..2]), None);
        assert!(keeps_to_picks(&g, &via_b));
        assert!(!keeps_to_picks(&g, &path(&[("r", 1), ("b", 0), ("m", 0)])));
        // The way for another pick is written from a path that made it; whoever left for good
        // never comes here.
        assert_eq!(way_with_pick(&g, &via_a, 0), Some(via_a.clone()));
        let own = way_with_pick(&g, &via_a, 1).unwrap();
        assert_eq!(decided_exit(&g, &own), Some(1));
        assert_eq!(own[..2], via_b[..2]);
        assert_eq!(way_with_pick(&g, &via_a, 2), None);
        // What was written on b's side of it looks back on b's way, though the beat before
        // was first written after a's.
        assert_eq!(origin_path(&g, "e").unwrap()[..3], via_b[..]);
        // That way is open until it goes back; the pick stays behind it.
        let (open, met) = forks(&g, &via_b);
        assert_eq!(
            (ids(open), ids(met)),
            (vec!["m".to_string()], vec!["r".to_string()])
        );
        // Saved and read again: the same.
        let j = serde_json::to_string(&g.beats["m"]).unwrap();
        assert_eq!(serde_json::from_str::<Beat>(&j).unwrap(), g.beats["m"]);
    }

    #[test]
    fn a_beat_two_ways_lead_to_is_judged_by_the_way_it_was_written() {
        // r -> a -> s (written there), and r -> b -> s (b rejoins s); "from here" at a.
        let mut g = Graph::default();
        let two = Next::Choices {
            choices: vec![
                Choice {
                    own: false,
                    label: "a".into(),
                    likely: None,
                    lasting: None,
                    way: None,
                    leaves: None,
                },
                Choice {
                    own: false,
                    label: "b".into(),
                    likely: None,
                    lasting: None,
                    way: None,
                    leaves: None,
                },
            ],
            meets: None,
        };
        g.apply(Record::Beat(beat("r", None, two)));
        g.apply(Record::Beat(beat("a", Some(("r", 0)), Next::Continue)));
        g.apply(Record::Beat(beat("b", Some(("r", 1)), Next::Continue)));
        g.apply(edge("r", 0, "a"));
        g.apply(edge("r", 1, "b"));
        g.apply(prompt("root", None, Scope::FromHere, 1));
        g.apply(prompt("at-a", Some("a"), Scope::FromHere, 2));
        let hop = |b: &str, e: Option<usize>| Hop {
            beat: b.into(),
            exit: e,
        };
        let via_a = vec![hop("r", Some(0)), hop("a", Some(0)), hop("s", None)];
        let via_b = vec![hop("r", Some(1)), hop("b", Some(0)), hop("s", None)];
        let mut s = beat("s", Some(("a", 0)), Next::End);
        s.used = Resolver::new(&g, &via_a[..2], Some("s")).used();
        g.apply(Record::Beat(s));
        g.apply(edge("a", 0, "s"));
        g.apply(edge("b", 0, "s"));
        assert_eq!(origin_path(&g, "s").unwrap(), via_a);
        // Up to date the way it was written, whichever way it's reached: before, it was
        // out of date by way of b, rewritten for b, then out of date by way of a, forever.
        assert!(!is_stale(&g, &via_a));
        assert!(!is_stale(&g, &via_b));
        // A change on the way it was written still counts, whichever way it's reached.
        g.apply(prompt("at-a-2", Some("a"), Scope::FromHere, 4));
        assert!(is_stale(&g, &via_b));
    }

    #[test]
    fn revisions_resolve_by_path_depth() {
        let mut g = Graph::default();
        let two = Next::Choices {
            choices: vec![
                Choice {
                    own: false,
                    label: "a".into(),
                    likely: None,
                    lasting: None,
                    way: None,
                    leaves: None,
                },
                Choice {
                    own: false,
                    label: "b".into(),
                    likely: None,
                    lasting: None,
                    way: None,
                    leaves: None,
                },
            ],
            meets: None,
        };
        g.apply(Record::Beat(beat("r", None, two)));
        g.apply(Record::Beat(beat("a", Some(("r", 0)), Next::Continue)));
        g.apply(Record::Beat(beat("b", Some(("r", 1)), Next::Continue)));
        g.apply(edge("r", 0, "a"));
        g.apply(edge("r", 1, "b"));
        g.apply(prompt("root", None, Scope::FromHere, 1));
        g.apply(prompt("at-a", Some("a"), Scope::FromHere, 2));
        g.apply(prompt("here-b", Some("b"), Scope::Here, 3));

        let pa = vec![
            Hop {
                beat: "r".into(),
                exit: Some(0),
            },
            Hop {
                beat: "a".into(),
                exit: None,
            },
        ];
        let pb = vec![
            Hop {
                beat: "r".into(),
                exit: Some(1),
            },
            Hop {
                beat: "b".into(),
                exit: None,
            },
        ];
        assert!(validate_path(&g, &pa));
        assert_eq!(
            Resolver::new(&g, &pa, None)
                .prompt(STORY_PROMPT)
                .unwrap()
                .rev,
            "at-a"
        );
        // `Here` only applies when re-running b itself.
        assert_eq!(
            Resolver::new(&g, &pb, None)
                .prompt(STORY_PROMPT)
                .unwrap()
                .rev,
            "root"
        );
        assert_eq!(
            Resolver::new(&g, &pb[..1], Some("b"))
                .prompt(STORY_PROMPT)
                .unwrap()
                .rev,
            "here-b"
        );
        // Retiring the deeper revision makes the root one win again.
        g.apply(Record::Retire {
            revs: vec!["at-a".into()],
        });
        assert_eq!(
            Resolver::new(&g, &pa, None)
                .prompt(STORY_PROMPT)
                .unwrap()
                .rev,
            "root"
        );
    }

    #[test]
    fn epochs_versions_and_pending_records() {
        let mut g = Graph::default();
        g.apply(Record::Beat(beat("r", None, Next::Continue)));
        let mut a = beat("a", Some(("r", 0)), Next::End);
        a.pending = true;
        g.apply(Record::Beat(a));
        g.apply(edge("r", 0, "a"));
        g.apply(Record::Beat(beat("a2", Some(("r", 0)), Next::End)));
        g.apply(edge("r", 0, "a2"));
        assert_eq!(g.versions("r", 0), ["a", "a2"]);
        assert_eq!(g.follow("r", 0, None).unwrap().id, "a2");
        assert_eq!(g.follow("r", 0, Some("a")).unwrap().id, "a");

        // Written out and read back, the versions keep their order, whatever their ids.
        g.apply(Record::Beat(beat("a1", Some(("r", 0)), Next::End)));
        g.apply(edge("r", 0, "a1"));
        let mut g2 = Graph::default();
        g.records(false).into_iter().for_each(|r| g2.apply(r));
        assert_eq!(g2.versions("r", 0), ["a", "a2", "a1"]);

        let recs = g.records(true);
        let mut g2 = Graph::default();
        recs.into_iter().for_each(|r| g2.apply(r));
        assert!(!g2.beats.contains_key("a"));
        assert_eq!(g2.versions("r", 0), ["a2", "a1"]);

        // Overwrite r: new epoch, old exits gone.
        let mut r = beat("r", None, Next::Continue);
        r.epoch = 1;
        g.apply(Record::Beat(r));
        assert!(g.versions("r", 0).is_empty());
        assert_eq!(g.reachable().len(), 1);
    }
}
