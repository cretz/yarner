//! A radio station: the DJ (the text model) writes each song from the station's vibe,
//! the listener's requests and reactions, and the library so far; the music model makes
//! it. Every song is kept in the station's library, and some come round again.
//!
//! The DJ decides what each song is; code only records it and picks what plays next
//! from what's made (requests first, a library song now and then as the station says).

use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::context::{Chat, hash_text};
use crate::model::{Graph, RadioSettings, Song, SongRequest};

/// The DJ's standing instructions.
pub const DJ_PROMPT: &str = "\
You are the DJ of a radio station that plays only songs made for it. You write the next song: a music model then makes it from what you write. The station's vibe is its identity: every song fits it, yet each is its own song (vary tempo, mood, instruments, voice, subject and form within the vibe, and never repeat a title or a hook from the station's library).

Reply with JSON:
- \"title\": the song's title (a few words).
- \"description\": one short sentence about the song for the station's library (what it's about and how it feels).
- \"caption\": the music in words for the music model: genre and style, mood, tempo (with BPM), key, the instruments, the vocals (voice, gender, how they sing) or \"instrumental\", the production and how it builds. Concrete, 25 to 60 words, no lyrics in it.
- \"lyrics\": what's sung, with section tags on their own lines ([verse], [chorus], [bridge], [outro]); short lines that sing well. Empty for an instrumental.
- \"instrumental\": true for a song without singing.
- \"seconds\": how long it runs.

The listener's reactions tell you what they like: lean towards what they liked and away from what they didn't, without copying either. A request from the listener comes first: make the song they asked for, in the station's sound unless they ask otherwise.";

/// What the DJ writes for one song.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SongOut {
    pub title: String,
    pub description: String,
    pub caption: String,
    #[serde(default)]
    pub lyrics: String,
    #[serde(default)]
    pub instrumental: bool,
    pub seconds: f32,
}

/// The shortest song the DJ may ask for (seconds).
pub const SONG_MIN: f32 = 30.0;

/// The JSON the DJ replies with.
pub fn schema(max_secs: f32) -> Value {
    json!({
        "type": "object",
        "properties": {
            "title": {"type": "string", "maxLength": 80},
            "description": {"type": "string", "maxLength": 240},
            "caption": {"type": "string", "maxLength": 600},
            "lyrics": {"type": "string", "maxLength": 3000},
            "instrumental": {"type": "boolean"},
            "seconds": {"type": "number", "minimum": SONG_MIN, "maximum": max_secs.max(SONG_MIN)},
        },
        "required": ["title", "description", "caption", "lyrics", "instrumental", "seconds"],
    })
}

/// Reads the DJ's reply, or says what to fix (for asking again).
pub fn parse(reply: &str, max_secs: f32) -> Result<SongOut, String> {
    let mut s: SongOut = serde_json::from_str(reply.trim())
        .map_err(|e| format!("Reply with the JSON object only ({e})."))?;
    s.title = s.title.trim().to_string();
    s.description = s.description.trim().to_string();
    s.caption = s.caption.trim().to_string();
    s.lyrics = s.lyrics.trim().to_string();
    s.seconds = s.seconds.clamp(SONG_MIN, max_secs.max(SONG_MIN));
    if s.title.is_empty() {
        return Err("Give the song a title.".into());
    }
    if s.caption.split_whitespace().count() < 8 {
        return Err(
            "Describe the music in the caption: style, mood, tempo, instruments, vocals.".into(),
        );
    }
    // Words to sing, not only section tags.
    let sung = s
        .lyrics
        .lines()
        .any(|l| !l.trim().is_empty() && !l.trim().starts_with('['));
    if !s.instrumental && !sung {
        return Err("Write the lyrics, or make it an instrumental.".into());
    }
    if s.instrumental {
        s.lyrics.clear();
    }
    Ok(s)
}

/// How many of the latest songs the DJ is shown.
const LIBRARY_SHOWN: usize = 40;

/// The DJ's turn for one song: the vibe, the library with the listener's reactions, and a
/// request if this song is for one.
pub fn dj_chat(
    graph: &Graph,
    vibe: &str,
    station_reference: bool,
    request: Option<&SongRequest>,
    max_secs: f32,
) -> Chat {
    let system = DJ_PROMPT.to_string();
    let sys = hash_text(&system);
    let mut user = String::new();
    user.push_str("STATION VIBE:\n");
    user.push_str(vibe.trim());
    user.push('\n');
    if station_reference {
        user.push_str("(The station has a reference recording: every song takes its sound after it. Write the caption to suit it.)\n");
    }
    let from = graph.songs.len().saturating_sub(LIBRARY_SHOWN);
    if graph.songs.is_empty() {
        user.push_str("\nTHE LIBRARY: empty. This is the station's first song.\n");
    } else {
        user.push_str("\nTHE LIBRARY (oldest first):\n");
        for s in &graph.songs[from..] {
            let r = match (s.reacted, s.liked) {
                (true, Some(true)) => " [liked]",
                (true, Some(false)) => " [didn't like]",
                _ => "",
            };
            user.push_str(&format!("- \"{}\": {}{r}\n", s.title, s.description));
        }
    }
    match request {
        Some(r) => {
            user.push_str("\nTHE LISTENER'S REQUEST (make this song):\n");
            user.push_str(r.text.trim());
            user.push('\n');
            if r.reference.is_some() {
                user.push_str("(They gave a recording for it: the song takes its sound after that one, not the station's.)\n");
            }
        }
        None => user.push_str("\nWrite the next song.\n"),
    }
    user.push_str(&format!(
        "\nIt runs between {} and {} seconds.",
        SONG_MIN as u32,
        max_secs.max(SONG_MIN) as u32
    ));
    Chat {
        system,
        sys,
        history: vec![],
        user,
    }
}

/// What a listener hears next.
#[derive(Clone, Debug, PartialEq)]
pub enum Pick {
    /// This song (made).
    Song(String),
    /// Nothing is made yet: wait for the next new one.
    Wait,
}

/// The next song for a listener who has heard `heard` (oldest first, repeats included),
/// from the station's songs (`ready`: those whose audio is made). A request's song goes
/// first; every `replay_every`-th song is from the library when the station replays (a
/// song not disliked and not heard within `no_repeat`, liked ones first); otherwise the
/// oldest new song. With nothing new made, a library song fills in.
pub fn pick_next(
    songs: &[Song],
    ready: &dyn Fn(&Song) -> bool,
    heard: &[String],
    s: &RadioSettings,
) -> Pick {
    let ever: HashSet<&String> = heard.iter().collect();
    let fresh: Vec<&Song> = songs
        .iter()
        .filter(|x| !ever.contains(&x.id) && ready(x))
        .collect();
    if let Some(r) = fresh.iter().find(|x| x.request.is_some()) {
        return Pick::Song(r.id.clone());
    }
    let recent: HashSet<&String> = heard.iter().rev().take(s.no_repeat as usize).collect();
    // Longest unheard first, liked ones ahead of the rest.
    let last_heard = |id: &String| heard.iter().rposition(|h| h == id).unwrap_or(0);
    let mut again: Vec<&Song> = songs
        .iter()
        .filter(|x| {
            ever.contains(&x.id) && !recent.contains(&x.id) && x.liked != Some(false) && ready(x)
        })
        .collect();
    again.sort_by_key(|x| (x.liked != Some(true), last_heard(&x.id)));
    // New songs heard in a row since the last replay.
    let mut seen = HashSet::new();
    let firsts = heard
        .iter()
        .enumerate()
        .map(|(i, h)| {
            let first = seen.insert(h.clone());
            (i, first)
        })
        .collect::<Vec<_>>();
    let run = firsts.iter().rev().take_while(|(_, f)| *f).count();
    let replay_due = s.replay && s.replay_every > 0 && run + 1 >= s.replay_every as usize;
    if replay_due && let Some(x) = again.first() {
        return Pick::Song(x.id.clone());
    }
    if let Some(x) = fresh.first() {
        return Pick::Song(x.id.clone());
    }
    match again.first() {
        Some(x) if s.replay => Pick::Song(x.id.clone()),
        _ => Pick::Wait,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(id: &str, liked: Option<bool>, request: bool) -> Song {
        Song {
            id: id.into(),
            title: id.into(),
            description: String::new(),
            caption: String::new(),
            lyrics: String::new(),
            seconds: 60.0,
            media: format!("m{id}"),
            request: request.then(|| "r".into()),
            liked,
            reacted: liked.is_some(),
            at: 0,
        }
    }

    fn ids(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn new_songs_play_in_order_and_a_request_goes_first() {
        let s = RadioSettings {
            replay: false,
            ..Default::default()
        };
        let songs = vec![song("a", None, false), song("b", None, false)];
        let all = |_: &Song| true;
        assert_eq!(pick_next(&songs, &all, &[], &s), Pick::Song("a".into()));
        assert_eq!(
            pick_next(&songs, &all, &ids(&["a"]), &s),
            Pick::Song("b".into())
        );
        let mut with = songs.clone();
        with.push(song("c", None, true));
        assert_eq!(
            pick_next(&with, &all, &ids(&["a"]), &s),
            Pick::Song("c".into())
        );
        // Nothing new made and no replays: wait.
        assert_eq!(pick_next(&songs, &all, &ids(&["a", "b"]), &s), Pick::Wait);
        let none = |_: &Song| false;
        assert_eq!(pick_next(&songs, &none, &[], &s), Pick::Wait);
    }

    #[test]
    fn replays_follow_the_stations_options() {
        let s = RadioSettings {
            replay: true,
            replay_every: 3,
            no_repeat: 2,
            ..Default::default()
        };
        let songs = vec![
            song("a", Some(false), false),
            song("b", None, false),
            song("c", Some(true), false),
            song("d", None, false),
            song("e", None, false),
        ];
        let all = |_: &Song| true;
        // Two new in a row: the third is a replay, never the disliked one, and never one
        // heard within the last two (c, d): b.
        assert_eq!(
            pick_next(&songs, &all, &ids(&["a", "b", "c", "d"]), &s),
            Pick::Song("b".into())
        );
        // Liked ones first once out of the no-repeat window.
        assert_eq!(
            pick_next(&songs, &all, &ids(&["a", "b", "c", "d", "e", "x", "y"]), &s),
            Pick::Song("c".into())
        );
        // Right after a replay: new again.
        assert_eq!(
            pick_next(&songs, &all, &ids(&["a", "b", "c", "b"]), &s),
            Pick::Song("d".into())
        );
        // Nothing new made: a library song fills in.
        assert_eq!(
            pick_next(&songs[1..3], &all, &ids(&["b", "c", "x", "y"]), &s),
            Pick::Song("c".into())
        );
    }

    #[test]
    fn a_reply_is_read_and_checked() {
        let ok = r#"{"title":" Neon Rain ","description":"A slow walk home.","caption":"city pop, 92 BPM, F major, warm Rhodes, slap bass, airy female vocals, gated drums","lyrics":"[verse]\nWet lights","instrumental":false,"seconds":500}"#;
        let s = parse(ok, 150.0).unwrap();
        assert_eq!(s.title, "Neon Rain");
        assert_eq!(s.seconds, 150.0);
        assert!(parse(&ok.replace("Wet lights", ""), 150.0).is_err());
        let inst = ok.replace("\"instrumental\":false", "\"instrumental\":true");
        assert_eq!(parse(&inst, 150.0).unwrap().lyrics, "");
        assert!(parse("nope", 150.0).is_err());
    }
}

/// What a listener says about a song before moving on (moving on never means either).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reaction {
    Liked,
    Disliked,
    NoOpinion,
}

impl Reaction {
    /// As a song keeps it.
    pub fn liked(self) -> Option<bool> {
        match self {
            Reaction::Liked => Some(true),
            Reaction::Disliked => Some(false),
            Reaction::NoOpinion => None,
        }
    }
}

/// A song as the player and the library show it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SongView {
    pub id: String,
    pub title: String,
    pub description: String,
    #[serde(default)]
    pub lyrics: String,
    pub seconds: f32,
    /// Its audio (a media id), playable once `ready`.
    pub media: String,
    pub ready: bool,
    /// Made, but its making failed for good.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub failed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub liked: Option<bool>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reacted: bool,
    /// Made for a request.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub requested: bool,
    /// How many times this listener has heard it.
    pub plays: usize,
    pub at: u64,
}

/// A listener's station: what's playing, what's being made, and the whole library.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RadioView {
    pub now: Option<SongView>,
    /// Asked for the next song and none is made yet.
    pub waiting: bool,
    /// What's under way, in words ("Writing a new song", "Making \"Neon Rain\"").
    pub making: Vec<String>,
    /// Requests not made into a song yet.
    pub requests: usize,
    /// Every song, newest first.
    pub library: Vec<SongView>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub finished: bool,
    /// New songs stopped: the last few all failed (the music model's error). A request
    /// tries again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failing: Option<String>,
}

/// Songs failed in a row before the station stops writing new ones.
pub const FAILING_RUN: usize = 3;

/// The station's newest [`FAILING_RUN`] songs all failed for good, or the newest was
/// refused (as the next would be): the newest one's error.
pub fn failing(g: &Graph) -> Option<String> {
    use crate::model::MediaStatus;
    if let Some(m) = g.songs.last().and_then(|s| g.media.get(&s.media))
        && m.status == MediaStatus::Failed
        && let Some(why) = m.error.as_ref().filter(|e| e.starts_with("refused: "))
    {
        return Some(why.clone());
    }
    if g.songs.len() < FAILING_RUN {
        return None;
    }
    let mut last = g
        .songs
        .iter()
        .rev()
        .take(FAILING_RUN)
        .map(|s| g.media.get(&s.media));
    let newest = last.next()??;
    (newest.status == MediaStatus::Failed
        && last.all(|m| m.is_some_and(|m| m.status == MediaStatus::Failed)))
    .then(|| {
        newest
            .error
            .clone()
            .unwrap_or_else(|| "the music model failed".into())
    })
}

/// The music of `s` failed for good.
pub fn song_failed(g: &Graph, s: &Song) -> bool {
    g.media
        .get(&s.media)
        .is_some_and(|m| m.status == crate::model::MediaStatus::Failed)
}

/// A song as shown, for a listener who has heard `heard`.
pub fn song_view(g: &Graph, s: &Song, heard: &[String]) -> SongView {
    use crate::model::MediaStatus;
    let status = g.media.get(&s.media).map(|m| m.status);
    SongView {
        id: s.id.clone(),
        title: s.title.clone(),
        description: s.description.clone(),
        lyrics: s.lyrics.clone(),
        seconds: s.seconds,
        media: s.media.clone(),
        ready: status == Some(MediaStatus::Ready),
        failed: status == Some(MediaStatus::Failed),
        liked: s.liked,
        reacted: s.reacted,
        requested: s.request.is_some(),
        plays: heard.iter().filter(|h| **h == s.id).count(),
        at: s.at,
    }
}
