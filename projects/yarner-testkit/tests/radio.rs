//! Radio stations against the mock thinfer.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use yarner_engine::model::{Kind, RadioSettings, STORY_PROMPT, Scope, Settings};
use yarner_engine::radio::Reaction;
use yarner_engine::{Advance, Config, Engine};
use yarner_format::{Install, KdfParams};
use yarner_testkit::mock::{MockThinfer, Timing};

const VIBE: &str = "Rainy-night city pop, 80s Tokyo, neon on wet streets.";

fn install(dir: &Path) -> Install {
    Install::open_with(dir, KdfParams::insecure_fast()).unwrap()
}

fn open(inst: &Install, mock: Arc<MockThinfer>) -> Engine {
    let story = inst.unlock("pw").unwrap().pop().unwrap();
    let cfg = Config {
        tool_rounds: 0,
        ..Config::default()
    };
    Engine::open(story, mock, cfg).unwrap()
}

/// A new station with its vibe (and `radio` settings), and a listener.
fn station(
    timing: Timing,
    radio: RadioSettings,
) -> (tempfile::TempDir, Install, Arc<MockThinfer>, Engine, String) {
    let dir = tempfile::tempdir().unwrap();
    let inst = install(dir.path());
    inst.create_story("pw", b"{}").unwrap();
    let mock = MockThinfer::new(timing);
    let e = open(&inst, mock.clone());
    e.make_kind(Kind::Radio).unwrap();
    e.set_prompt(STORY_PROMPT, VIBE, None, Scope::FromHere)
        .unwrap();
    e.set_settings(
        Settings {
            radio,
            ..Settings::default()
        },
        None,
    )
    .unwrap();
    let play = e.new_play("listen").unwrap();
    e.activate(&play);
    (dir, inst, mock, e, play)
}

/// On to the next song (reacting as given), waiting till one is made.
async fn next(e: &Engine, play: &str, r: Option<Reaction>) -> Advance {
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    let mut r = r;
    loop {
        match e.radio_next(play, r.take()).unwrap() {
            Advance::Waiting => {}
            other => return other,
        }
        assert!(std::time::Instant::now() < deadline, "no song came");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

fn now(e: &Engine, play: &str) -> yarner_engine::radio::SongView {
    e.radio_view(play).unwrap().now.expect("a song playing")
}

/// A wav to give as a reference recording.
fn reference(e: &Engine) -> String {
    e.upload_media(
        &yarner_testkit::mock::wav(1.0),
        "audio/wav",
        "a reference",
        vec![],
    )
    .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_station_plays_songs_one_after_another_and_asks_how_each_went() {
    let (_dir, _inst, mock, e, play) = station(
        Timing::instant(),
        RadioSettings {
            replay: false,
            ..Default::default()
        },
    );
    assert_eq!(next(&e, &play, None).await, Advance::Moved);
    let first = now(&e, &play);
    assert!(first.ready);
    // Moving on needs a reaction.
    assert!(e.radio_next(&play, None).is_err(), "moved on without one");
    assert_eq!(next(&e, &play, Some(Reaction::Liked)).await, Advance::Moved);
    let second = now(&e, &play);
    assert_ne!(first.id, second.id);
    // A reaction given before moving on counts.
    e.react(&second.id, Reaction::Disliked).unwrap();
    assert_eq!(next(&e, &play, None).await, Advance::Moved);
    let view = e.radio_view(&play).unwrap();
    assert!(view.library.len() >= 3);
    let liked = view.library.iter().find(|s| s.id == first.id).unwrap();
    assert_eq!((liked.reacted, liked.liked), (true, Some(true)));
    // The DJ heard the vibe and the reactions; the music model got what the DJ wrote.
    // (Songs are written ahead: one already under way hadn't heard the last reaction.)
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    let stats = loop {
        let s = mock.stats();
        if (s.dj_turns.iter().any(|t| t.contains("[didn't like]"))
            && s.songs.iter().any(|x| x.lyrics.is_empty()))
            || std::time::Instant::now() > deadline
        {
            break s;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    assert!(stats.dj_turns.iter().all(|t| t.contains(VIBE)));
    assert!(stats.dj_turns.iter().any(|t| t.contains("[liked]")));
    assert!(stats.dj_turns.iter().any(|t| t.contains("[didn't like]")));
    assert!(stats.songs.iter().all(|s| s.model == "acestep-1.5-turbo"));
    assert!(stats.songs.iter().any(|s| s.lyrics.contains("[chorus]")));
    assert!(
        stats.songs.iter().any(|s| s.lyrics.is_empty()),
        "an instrumental"
    );
    assert!(stats.songs.iter().all(|s| !s.reference));
}

/// Songs whose music failed for good aren't songs ready ahead: the DJ writes more. After
/// a run of failures the station stops writing and says why; a request tries again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn failed_songs_dont_stop_the_station() {
    let (_dir, _inst, mock, e, play) = station(
        Timing::instant(),
        RadioSettings {
            replay: false,
            // One at a time, so the failures below all fall on the first two songs.
            songs_ahead: 1,
            ..Default::default()
        },
    );
    // Every try of the first two songs fails (3 tries each).
    mock.fail_media(6);
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    loop {
        if e.radio_next(&play, None).unwrap() == Advance::Moved {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "no song after failures: {:?}",
            e.radio_view(&play).unwrap()
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(now(&e, &play).ready);
    let view = e.radio_view(&play).unwrap();
    assert!(view.library.iter().filter(|s| s.failed).count() >= 2);
    assert!(view.failing.is_none());

    // A music model that's broken: the station stops after a run of failures, says why,
    // and isn't counted as stuck.
    mock.fail_media(u32::MAX);
    e.react(&now(&e, &play).id, Reaction::NoOpinion).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    let reason = loop {
        let _ = e.radio_next(&play, Some(Reaction::NoOpinion)).unwrap();
        let v = e.radio_view(&play).unwrap();
        if let Some(r) = v.failing {
            break r;
        }
        assert!(std::time::Instant::now() < deadline, "never said: {v:?}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    assert!(!reason.is_empty());
    let songs = e.radio_view(&play).unwrap().library.len();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        e.radio_view(&play).unwrap().library.len(),
        songs,
        "kept writing"
    );
    assert!(e.stalls().is_empty(), "{:?}", e.stalls());
    // Fixed, and a request: it plays.
    mock.fail_media(0);
    e.request_song("anything at all", None).unwrap();
    assert_eq!(
        next(&e, &play, Some(Reaction::NoOpinion)).await,
        Advance::Moved
    );
    assert!(e.radio_view(&play).unwrap().failing.is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_request_plays_next_with_its_own_recording() {
    let (_dir, _inst, mock, e, play) = station(Timing::instant(), RadioSettings::default());
    let station_ref = reference(&e);
    e.set_settings(
        Settings {
            radio: RadioSettings {
                station_reference: Some(station_ref),
                ..Default::default()
            },
            ..Settings::default()
        },
        None,
    )
    .unwrap();
    // Songs made from now on take the station's sound.
    next(&e, &play, None).await;
    // (One already on its way when the setting changed goes without.)
    let first = loop {
        let songs = mock.stats().songs;
        if let Some(i) = songs.iter().position(|s| s.reference)
            && songs.len() > i + 1
        {
            break i;
        }
        next(&e, &play, Some(Reaction::NoOpinion)).await;
    };
    assert!(
        mock.stats().songs[first..].iter().all(|s| s.reference),
        "the station's sound"
    );
    let own = reference(&e);
    e.request_song("a song about the ocean at dawn", Some(own))
        .unwrap();
    // Up next once made, ahead of songs made before it.
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    while !e
        .radio_view(&play)
        .unwrap()
        .library
        .iter()
        .any(|s| s.requested && s.ready)
    {
        assert!(std::time::Instant::now() < deadline, "never made");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    next(&e, &play, Some(Reaction::NoOpinion)).await;
    assert!(now(&e, &play).requested, "the request plays next");
    let stats = mock.stats();
    assert!(
        stats
            .dj_turns
            .iter()
            .any(|t| t.contains("THE LISTENER'S REQUEST") && t.contains("the ocean at dawn"))
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn songs_are_deleted_one_or_many_and_the_rest_are_kept() {
    let (_dir, inst, mock, e, play) = station(
        Timing::instant(),
        RadioSettings {
            songs_ahead: 3,
            ..Default::default()
        },
    );
    for i in 0..4 {
        let r = (i > 0).then_some(Reaction::Liked);
        next(&e, &play, r).await;
    }
    // (One ahead of the song playing: made a moment after it starts.)
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    let library = loop {
        let library = e.radio_view(&play).unwrap().library;
        if library.len() >= 5 {
            break library;
        }
        assert!(std::time::Instant::now() < deadline, "{}", library.len());
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    let ids: Vec<String> = library.iter().map(|s| s.id.clone()).collect();
    assert_eq!(e.delete_songs(&ids[..1]).unwrap(), 1);
    assert_eq!(e.delete_songs(&ids[1..3]).unwrap(), 2);
    let left: Vec<String> = e
        .radio_view(&play)
        .unwrap()
        .library
        .iter()
        .map(|s| s.id.clone())
        .collect();
    assert!(ids[..3].iter().all(|id| !left.contains(id)));
    // Kept as they are: opened again, and compacted.
    e.deactivate(&play);
    drop(e);
    let e = open(&inst, mock);
    let again: Vec<String> = e
        .radio_view(&play)
        .unwrap()
        .library
        .iter()
        .map(|s| s.id.clone())
        .filter(|id| ids.contains(id))
        .collect();
    assert_eq!(again, ids[3..].to_vec());
    e.compact().unwrap();
    drop(e);
    let e = open(&inst, MockThinfer::new(Timing::instant()));
    let lib = e.radio_view(&play).unwrap().library;
    assert!(lib.iter().all(|s| s.ready || !ids[3..].contains(&s.id)));
    assert!(ids[3..].iter().all(|id| lib.iter().any(|s| &s.id == id)));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn deleting_a_song_being_made_stops_it() {
    let (_dir, _inst, mock, e, play) = station(
        Timing {
            audio: Duration::from_millis(1500),
            ..Timing::instant()
        },
        RadioSettings::default(),
    );
    let _ = e.radio_next(&play, None);
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    let making = loop {
        assert!(std::time::Instant::now() < deadline, "no song being made");
        let v = e.radio_view(&play).unwrap();
        // The oldest not made yet: the one being made (one song at a time).
        let running = e
            .queue_for(None)
            .await
            .iter()
            .any(|j| j.running && j.kind == Some(yarner_engine::backend::JobKind::Music));
        if let Some(s) = v.library.iter().rev().find(|s| !s.ready)
            && running
        {
            break s.id.clone();
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    };
    let before = mock.stats().cancelled;
    e.delete_songs(std::slice::from_ref(&making)).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while mock.stats().cancelled == before {
        assert!(std::time::Instant::now() < deadline, "its making went on");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn library_songs_come_round_again_as_the_station_says() {
    let (_dir, _inst, _mock, e, play) = station(
        Timing::instant(),
        RadioSettings {
            replay: true,
            replay_every: 2,
            no_repeat: 1,
            songs_ahead: 2,
            ..Default::default()
        },
    );
    let mut heard = vec![];
    for i in 0..8 {
        let r = match i {
            0 => None,
            1 => Some(Reaction::Disliked),
            _ => Some(Reaction::Liked),
        };
        next(&e, &play, r).await;
        heard.push(now(&e, &play).id);
    }
    let disliked = &heard[0];
    let again: Vec<&String> = heard
        .iter()
        .enumerate()
        .filter(|(i, id)| heard[..*i].contains(id))
        .map(|(_, id)| id)
        .collect();
    assert!(!again.is_empty(), "nothing came round again: {heard:?}");
    assert!(!again.contains(&disliked), "a disliked song came back");
    for w in heard.windows(2) {
        assert_ne!(w[0], w[1], "the same song twice in a row");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_finished_station_makes_nothing_new() {
    let (_dir, _inst, mock, e, play) = station(
        Timing::instant(),
        RadioSettings {
            replay: false,
            ..Default::default()
        },
    );
    next(&e, &play, None).await;
    e.set_finished(true).unwrap();
    assert!(e.request_song("more", None).is_err());
    // A song already being written when the station is finished is still counted.
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    while !e.idle() {
        assert!(std::time::Instant::now() < deadline, "never went idle");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let made = mock.stats().dj_turns.len();
    // Through what's made, then the end, never a wait.
    for _ in 0..10 {
        match e.radio_next(&play, Some(Reaction::NoOpinion)).unwrap() {
            Advance::Moved => {}
            Advance::Ended => break,
            Advance::Waiting => panic!("waits on a finished station"),
        }
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(mock.stats().dj_turns.len(), made, "wrote another song");
    assert!(e.stalls().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn nothing_of_a_station_is_on_disk_in_plaintext() {
    let (dir, _inst, _mock, e, play) = station(Timing::instant(), RadioSettings::default());
    e.request_song("a lullaby for a lighthouse keeper", None)
        .unwrap();
    for i in 0..3 {
        next(&e, &play, (i > 0).then_some(Reaction::Liked)).await;
    }
    e.compact().unwrap();
    drop(e);
    let secrets = [
        "Rainy-night city pop",
        "lullaby for a lighthouse",
        "Mock Song",
        "Mock and roll",
        "warm electric piano",
        "A mock song for tests",
    ];
    for f in walk(dir.path()) {
        let bytes = std::fs::read(&f).unwrap();
        let text = String::from_utf8_lossy(&bytes);
        for s in secrets {
            assert!(!text.contains(s), "{s:?} in plaintext in {}", f.display());
        }
    }
}

fn walk(dir: &Path) -> Vec<std::path::PathBuf> {
    let mut out = vec![];
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            out.extend(walk(&p));
        } else {
            out.push(p);
        }
    }
    out
}

/// Whatever the listener does (moves on, plays library songs, requests, deletes,
/// failures, pausing), one waiting for the next song always has one under way.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_waiting_listener_always_has_a_song_under_way() {
    tokio::join!(chaos(1, 60), chaos(2, 60), chaos(3, 60));
}

async fn chaos(seed: u64, steps: usize) {
    let (_dir, _inst, mock, e, play) = station(
        Timing {
            text: Duration::from_millis(15),
            audio: Duration::from_millis(30),
            ..Timing::instant()
        },
        RadioSettings {
            replay_every: 3,
            no_repeat: 2,
            ..Default::default()
        },
    );
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    let mut rnd = move |n: u64| {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x % n
    };
    let grace = Duration::from_millis(1500);
    let mut since: Option<std::time::Instant> = None;
    let mut paused = false;
    for step in 0..steps {
        let lib = e.radio_view(&play).unwrap().library;
        let what = match rnd(100) {
            0..=9 if !lib.is_empty() => {
                let pick: Vec<String> = lib
                    .iter()
                    .filter(|_| rnd(3) == 0)
                    .map(|s| s.id.clone())
                    .collect();
                let _ = e.delete_songs(&pick);
                "delete"
            }
            10..=17 => {
                let _ = e.request_song(&format!("request {step}"), None);
                "request"
            }
            18..=25 if !lib.is_empty() => {
                let s = &lib[rnd(lib.len() as u64) as usize];
                let _ = e.radio_play(&play, &s.id);
                "play from library"
            }
            26..=30 => {
                mock.fail_media(1 + rnd(2) as u32);
                "failing songs"
            }
            31..=33 => {
                paused = !paused;
                e.set_paused(paused);
                "pause toggle"
            }
            34..=37 => {
                e.set_prompt(
                    STORY_PROMPT,
                    &format!("{VIBE} Take {step}."),
                    None,
                    Scope::FromHere,
                )
                .unwrap();
                "vibe changed"
            }
            _ => "next",
        };
        let r = match rnd(3) {
            0 => Reaction::Liked,
            1 => Reaction::Disliked,
            _ => Reaction::NoOpinion,
        };
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        let mut reaction = Some(r);
        loop {
            match e.radio_next(&play, reaction.take()) {
                Ok(Advance::Waiting) => {}
                Ok(_) => break,
                Err(err) => panic!("seed {seed}: next after {what}: {err}"),
            }
            if paused {
                paused = false;
                e.set_paused(false);
            }
            let s = e.stalls();
            if s.is_empty() {
                since = None;
            } else {
                let t = *since.get_or_insert_with(std::time::Instant::now);
                assert!(
                    t.elapsed() < grace,
                    "seed {seed}: stalled after {what}: {s:?}"
                );
            }
            assert!(
                std::time::Instant::now() < deadline,
                "seed {seed}: stuck after {what} (stalls {s:?})"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        since = None;
    }
}
