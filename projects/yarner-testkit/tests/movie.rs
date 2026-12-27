//! Movie mode against the mock thinfer.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use yarner_engine::model::{
    Graph, Join, MediaKind, MediaStatus, Next, STORY_PROMPT, STYLE_PROMPT, Scope, Settings, Show,
};
use yarner_engine::{Config, Engine};
use yarner_format::{Install, KdfParams};
use yarner_testkit::mock::{MockThinfer, Timing};

fn install(dir: &Path) -> Install {
    Install::open_with(dir, KdfParams::insecure_fast()).unwrap()
}

fn open(inst: &Install, mock: Arc<MockThinfer>) -> Engine {
    let story = inst.unlock("pw").unwrap().pop().unwrap();
    let cfg = Config {
        tool_rounds: 0,
        away_secs: 0.0,
        // Short conversations: fresh turns (with the plan given again) come often.
        segment: 3,
        ..Config::default()
    };
    Engine::open(story, mock, cfg).unwrap()
}

async fn settle(e: &Engine) {
    let deadline = std::time::Instant::now() + Duration::from_secs(120);
    while std::time::Instant::now() < deadline {
        if e.idle() {
            tokio::time::sleep(Duration::from_millis(30)).await;
            if e.idle() {
                return;
            }
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("engine never went idle");
}

/// The film from its first clip on: each clip's beat id.
fn film(g: &Graph) -> Vec<String> {
    let mut out = vec![];
    let mut at = g.root.clone();
    while let Some(b) = at.and_then(|id| g.beats.get(&id)) {
        out.push(b.id.clone());
        at = g.versions(&b.id, 0).last().cloned();
        if out.len() > 200 {
            break;
        }
    }
    out
}

fn video_of<'a>(g: &'a Graph, beat: &str) -> &'a yarner_engine::model::Media {
    match &g.beats[beat].show {
        Show::New { media } => &g.media[media],
        other => panic!("clip {beat} shows {other:?}"),
    }
}

/// A reference picture of `name`.
fn picture(e: &Engine, name: &str) -> Vec<yarner_engine::model::RefImage> {
    let png = yarner_testkit::png::placeholder(16, 16, 1);
    let media = e
        .upload_media(&png, "image/png", name, vec![name.into()])
        .unwrap();
    vec![yarner_engine::model::RefImage {
        media,
        caption: name.into(),
        use_for: String::new(),
    }]
}

/// A short movie, made whole in the background.
async fn made_movie(take_clips: u32) -> (tempfile::TempDir, Arc<MockThinfer>, Engine, String) {
    made_movie_watched(take_clips, true).await
}

/// `watched`: someone is watching while it's made (else it's made with nobody there,
/// as "Make it" in Setup does before anyone starts it).
async fn made_movie_watched(
    take_clips: u32,
    watched: bool,
) -> (tempfile::TempDir, Arc<MockThinfer>, Engine, String) {
    let dir = tempfile::tempdir().unwrap();
    let inst = install(dir.path());
    inst.create_story("pw", b"{}").unwrap();
    let mock = MockThinfer::new(Timing::instant());
    mock.end_at(8);
    let e = open(&inst, mock.clone());
    e.set_prompt(
        STORY_PROMPT,
        "A keeper finds the lamp signals something under the sea.",
        None,
        Scope::FromHere,
    )
    .unwrap();
    e.set_prompt(STYLE_PROMPT, "moody watercolor", None, Scope::FromHere)
        .unwrap();
    // A voice in words only (no clip of it made).
    let voice = yarner_engine::model::Voice {
        description: "a low, unhurried voice".into(),
        ..Default::default()
    };
    e.put_object(
        None,
        "Mira",
        "the keeper, green oilskin",
        picture(&e, "Mira"),
        true,
        Some(voice),
        None,
    )
    .unwrap();
    e.make_kind(yarner_engine::model::Kind::Movie).unwrap();
    e.set_settings(
        Settings {
            // 30 s to a minute: the mock's 4 s clips end it at the 8th.
            movie: yarner_engine::model::MovieSettings {
                min_minutes: 0.5,
                max_minutes: 1.0,
                take_clips,
                ..Default::default()
            },
            ..Settings::default()
        },
        None,
    )
    .unwrap();
    let play = if watched {
        let p = e.new_play("watch").unwrap();
        e.activate(&p);
        p
    } else {
        String::new()
    };
    e.set_fill(true);
    for _ in 0..20 {
        // The queue speaks of clips, never of a story's screens.
        for j in e.queue_for(None).await {
            let l = j.label.unwrap_or_default();
            assert!(!l.contains("screen") && !l.contains("opening"), "{l}");
        }
        settle(&e).await;
        let done = e.with_graph(|g| {
            let f = film(g);
            f.last().is_some_and(|b| g.beats[b].next == Next::End)
                && f.iter()
                    .all(|b| video_of(g, b).status == MediaStatus::Ready)
        });
        if done {
            break;
        }
    }
    (dir, mock, e, play)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_movie_is_made_clip_after_clip_to_its_end() {
    let (_dir, mock, e, play) = made_movie(2).await;
    let stats = mock.stats();
    // Notes show the whole plan with the reader's clip marked, just before it (the
    // reader on the film's third clip).
    let third = e.with_graph(|g| film(g)[2].clone());
    e.jump(&play, &third, None).unwrap();
    let whole = e.plan_view(&play).unwrap().expect("the whole plan");
    let at = e.play_view(&play).unwrap().depth;
    assert_eq!(whole.matches(">>> This clip:").count(), 1, "{whole}");
    assert!(
        whole.contains(&format!(">>> This clip:\n  Clip {at} [")),
        "{whole}"
    );
    e.with_graph(|g| {
        let f = film(g);
        assert!(f.len() >= 4, "only {} clips", f.len());
        assert_eq!(
            g.beats[f.last().unwrap()].next,
            Next::End,
            "the film never ended ({} clips, {} beats)",
            f.len(),
            g.beats.len()
        );
        let mut take = 0;
        let mut continued = 0;
        for (i, b) in f.iter().enumerate() {
            let beat = &g.beats[b];
            let clip = beat.clip.as_ref().expect("every beat is a clip");
            let text = clip.text.as_ref().expect("each clip is written out");
            assert!(!text.shots.is_empty(), "clip {i} has no shots");
            // The plan's looks go with it, word for word.
            assert!(
                text.cast.iter().any(|c| c.look == "a grey coat, wet"),
                "clip {i} lost the plan's looks"
            );
            // The video model's own format: looks are defined, never "Name: look".
            let p = &video_of(g, b).prompt;
            assert!(p.starts_with("subject_definitions:"), "{p}");
            assert!(!p.contains("Mira: a grey coat"), "{p}");
            assert_eq!(
                clip.plan.is_some(),
                i == 0,
                "the plan is kept on the first clip"
            );
            assert!(
                !matches!(beat.next, Next::Choices { .. }),
                "a movie offers no choices"
            );
            let v = video_of(g, b);
            assert_eq!(v.kind, MediaKind::Video);
            assert_eq!(v.status, MediaStatus::Ready, "clip {i}'s video wasn't made");
            assert!(v.detailed, "the storyteller's prompt goes as written");
            assert!(
                beat.voices.is_empty() && beat.sounds.is_empty(),
                "sound is the video's"
            );
            match clip.join {
                Join::Cut => {
                    take = 1;
                    assert!(v.after.is_none());
                }
                Join::Continue => {
                    take += 1;
                    continued += 1;
                    assert!(i > 0, "the opening clip can't continue");
                    assert_eq!(v.after.as_deref(), Some(f[i - 1].as_str()));
                }
            }
            assert!(take <= 2, "a take ran past its longest");
        }
        assert!(continued > 0, "no take carried on");
        assert_eq!(
            stats.videos_continued, continued,
            "each continued from a frame"
        );
        // Each clip keeps its last frame, and the next one carries on from that frame
        // itself (lossless), not from its video.
        for b in &f {
            assert!(
                video_of(g, b).last_frame.is_some(),
                "clip {b}: no last frame kept"
            );
        }
        assert_eq!(
            stats.videos_from_frame, continued,
            "carried on from a kept frame"
        );
    });
    // Planned once, then each clip written from its place in the plan; the plan's last
    // clip ends the film.
    assert_eq!(stats.plan_turns.len(), 1, "planned more than once");
    assert_eq!(stats.script_turns, 2, "a draft, and written again once");
    assert!(
        stats.plan_turns[0].contains(&yarner_testkit::mock::SCRIPT.replace("MIRA:", "[1] MIRA:")),
        "the plan is laid out from the script, its spoken line numbered"
    );
    assert!(
        stats
            .clip_turns
            .iter()
            .any(|t| t.contains("Planned, moment by moment") && t.contains(" s) Mira"))
    );
    e.with_graph(|g| {
        let f = film(g);
        let plan = g.beats[&f[0]].clip.as_ref().unwrap().plan.as_ref().unwrap();
        assert_eq!(plan.clips().len(), f.len(), "the film is the plan's clips");
    });
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn every_clip_cuts_when_takes_are_one_clip() {
    let (_dir, mock, e, _play) = made_movie(1).await;
    e.with_graph(|g| {
        let f = film(g);
        assert!(f.len() >= 4);
        assert!(
            f.iter()
                .all(|b| g.beats[b].clip.as_ref().unwrap().join == Join::Cut)
        );
    });
    assert_eq!(mock.stats().videos_continued, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_clip_made_again_remakes_its_take_to_the_next_cut() {
    let (_dir, _mock, e, _play) = made_movie(2).await;
    // A cut followed by a continue, then a cut.
    let (first, second, third) = e.with_graph(|g| {
        let f = film(g);
        let i = (0..f.len().saturating_sub(2))
            .find(|&i| {
                let j = |k: usize| g.beats[&f[k]].clip.as_ref().unwrap().join;
                j(i) == Join::Cut && j(i + 1) == Join::Continue && j(i + 2) == Join::Cut
            })
            .expect("a two-clip take followed by a cut");
        (
            video_of(g, &f[i]).id.clone(),
            video_of(g, &f[i + 1]).id.clone(),
            video_of(g, &f[i + 2]).id.clone(),
        )
    });
    let tries = |e: &Engine, m: &str| e.with_graph(|g| g.media[m].made.tries);
    let (t2, t3) = (tries(&e, &second), tries(&e, &third));
    e.retry_media(&first, None).unwrap();
    for _ in 0..5 {
        settle(&e).await;
        if tries(&e, &second) > t2 {
            break;
        }
    }
    assert_eq!(tries(&e, &first), 1, "the clip was made again");
    assert!(
        tries(&e, &second) > t2,
        "the take's next clip was made again from it"
    );
    assert_eq!(tries(&e, &third), t3, "past the cut nothing changes");
    e.with_graph(|g| {
        let first = &g.media[&first];
        let sent = g.media[&second].made.sent.as_ref().unwrap();
        assert_eq!(
            sent.after_take.as_deref(),
            Some(format!("{}#{}", first.id, first.made.tries).as_str()),
            "made from the new take's last frame"
        );
    });
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn nothing_of_a_movie_is_on_disk_in_plaintext() {
    let (dir, _mock, e, _play) = made_movie(2).await;
    let mut secrets: Vec<String> = vec![
        "A keeper finds the lamp signals something under the sea.".into(),
        "moody watercolor".into(),
        "the keeper, green oilskin".into(),
    ];
    e.with_graph(|g| {
        for b in g.beats.values() {
            secrets.extend(b.lines.iter().map(|l| l.text.clone()));
            if let Some(c) = &b.clip {
                if let Some(t) = &c.text {
                    secrets.push(t.ends.clone());
                    secrets.extend(t.shots.iter().map(|s| s.opens.clone()));
                }
                if let Some(p) = &c.plan {
                    secrets.push(p.story.clone());
                }
            }
        }
        for m in g.media.values() {
            secrets.push(m.prompt.clone());
            secrets.extend(m.made.sent.iter().map(|s| s.prompt.clone()));
        }
    });
    secrets.retain(|s| !s.is_empty());
    let mut files = vec![];
    let mut stack = vec![dir.path().to_path_buf()];
    while let Some(d) = stack.pop() {
        for x in std::fs::read_dir(d).unwrap() {
            let p = x.unwrap().path();
            if p.is_dir() {
                stack.push(p)
            } else {
                files.push(p)
            }
        }
    }
    assert!(files.len() >= 5, "{files:?}");
    for f in files {
        let bytes = std::fs::read(&f).unwrap();
        for s in &secrets {
            let s = s.as_bytes();
            for w in s.windows(12.min(s.len())).step_by(4) {
                assert!(
                    !bytes.windows(w.len()).any(|x| x == w),
                    "{:?} in {}",
                    String::from_utf8_lossy(w),
                    f.display()
                );
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_voice_with_no_clip_is_described_in_words() {
    let (_dir, _mock, e, _play) = made_movie(2).await;
    e.with_graph(|g| {
        let mut spoke = 0;
        for b in film(g) {
            let beat = &g.beats[&b];
            if !beat
                .clip
                .as_ref()
                .unwrap()
                .speaking
                .iter()
                .any(|n| n == "Mira")
            {
                continue;
            }
            spoke += 1;
            let sent = video_of(g, &b).made.sent.as_ref().expect("sent");
            assert_eq!(sent.voices, 0);
            assert!(
                sent.prompt.contains("in a low, unhurried voice, says"),
                "{}",
                sent.prompt
            );
        }
        assert!(spoke > 0, "Mira never spoke");
    });
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_movie_needs_a_picture_of_everyone() {
    let dir = tempfile::tempdir().unwrap();
    let inst = install(dir.path());
    inst.create_story("pw", b"{}").unwrap();
    let mock = MockThinfer::new(Timing::instant());
    let e = open(&inst, mock.clone());
    e.set_prompt(STORY_PROMPT, "A keeper and a lamp.", None, Scope::FromHere)
        .unwrap();
    e.put_object(
        None,
        "Mira",
        "the keeper",
        picture(&e, "Mira"),
        true,
        None,
        None,
    )
    .unwrap();
    e.put_object(None, "Tomas", "a fisherman", vec![], true, None, None)
        .unwrap();
    e.make_kind(yarner_engine::model::Kind::Movie).unwrap();
    e.set_settings(
        Settings {
            ..Settings::default()
        },
        None,
    )
    .unwrap();
    let play = e.new_play("watch").unwrap();
    e.activate(&play);
    e.set_fill(true);
    settle(&e).await;
    assert!(mock.stats().clip_turns.is_empty(), "a clip was written");
    assert!(e.with_graph(|g| g.beats.is_empty()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_movie_is_made_to_its_end_with_nobody_watching() {
    // All cuts: no continue pulls in the video of the clip before it.
    let (_dir, _mock, e, _play) = made_movie_watched(1, false).await;
    e.with_graph(|g| {
        let f = film(g);
        assert!(f.len() >= 4, "only {} clips", f.len());
        assert_eq!(g.beats[f.last().unwrap()].next, Next::End);
        // Every clip filmed, the first one too (2026-12-08: the opening's video was
        // never asked for with nobody watching).
        for (i, b) in f.iter().enumerate() {
            assert_eq!(
                video_of(g, b).status,
                MediaStatus::Ready,
                "clip {} not filmed",
                i + 1
            );
        }
    });
}

/// How long each clip took to write and to film is kept with it (and shown).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn each_clip_keeps_how_long_it_took() {
    let (_dir, _mock, e, play) = made_movie(2).await;
    e.with_graph(|g| {
        for b in film(g) {
            assert!(g.beats[&b].took_secs.is_some(), "clip {b}: no writing time");
            assert!(
                video_of(g, &b).made.took_secs.is_some(),
                "clip {b}: no filming time"
            );
        }
    });
    let v = e.film_view(Some(&play));
    assert!(
        v.clips
            .iter()
            .all(|c| c.took.writing.is_some() && c.took.screen.is_some())
    );
}

/// What comes after a clip deleted while its video is being filmed: the filming is
/// cancelled (nothing can show it), and the clip is written and filmed again (2026-12-04
/// alpha: a deleted clip's video kept on filming).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn deleting_a_clip_being_filmed_cancels_its_filming() {
    let dir = tempfile::tempdir().unwrap();
    let inst = install(dir.path());
    inst.create_story("pw", b"{}").unwrap();
    let mock = MockThinfer::new(Timing {
        video: Duration::from_millis(1500),
        ..Timing::instant()
    });
    mock.end_at(3);
    let e = open(&inst, mock.clone());
    e.set_prompt(STORY_PROMPT, "A keeper and a lamp.", None, Scope::FromHere)
        .unwrap();
    e.put_object(
        None,
        "Mira",
        "the keeper",
        picture(&e, "Mira"),
        false,
        None,
        None,
    )
    .unwrap();
    e.make_kind(yarner_engine::model::Kind::Movie).unwrap();
    e.set_settings(
        Settings {
            movie: yarner_engine::model::MovieSettings {
                min_minutes: 0.15,
                max_minutes: 0.25,
                ..Default::default()
            },
            ..Settings::default()
        },
        None,
    )
    .unwrap();
    let p = e.new_play("watch").unwrap();
    e.activate(&p);
    // The second clip written and its video under way.
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    let second = loop {
        assert!(
            std::time::Instant::now() < deadline,
            "the second clip never started filming"
        );
        let filming = e.with_graph(|g| {
            let f = film(g);
            f.get(1)
                .filter(|_| video_of(g, &f[0]).status == MediaStatus::Ready)
                .map(|b| (b.clone(), video_of(g, b).id.clone(), video_of(g, b).status))
        });
        if let Some((b, m, MediaStatus::Requested)) = filming
            && e.queue_for(None).await.iter().any(|j| !j.lined)
        {
            break (b, m);
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    };
    let first = e.with_graph(|g| g.root.clone().unwrap());
    e.jump(&p, &first, None).unwrap();
    let before = mock.stats().cancelled_media;
    e.delete_from(&p, false).unwrap();
    settle(&e).await;
    assert!(
        mock.stats().cancelled_media > before,
        "the deleted clip's filming went on"
    );
    e.with_graph(|g| {
        assert_ne!(
            g.media[&second.1].status,
            MediaStatus::Ready,
            "filmed anyway"
        );
        let f = film(g);
        assert!(
            f.len() >= 2 && f[1] != second.0,
            "the clip wasn't written again"
        );
        assert_eq!(video_of(g, &f[1]).status, MediaStatus::Ready);
    });
}

/// A clip being filmed is never paused to write what comes next: a movie is made in
/// order (2026-12-04 alpha: the next clip's writing paused a clip being filmed, and the
/// video model was swapped out and back).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn writing_never_pauses_a_clip_being_filmed() {
    let dir = tempfile::tempdir().unwrap();
    let inst = install(dir.path());
    inst.create_story("pw", b"{}").unwrap();
    let mock = MockThinfer::new(Timing {
        text: Duration::from_millis(150),
        video: Duration::from_millis(1500),
        ..Timing::instant()
    });
    mock.end_at(6);
    let e = open(&inst, mock.clone());
    e.set_prompt(STORY_PROMPT, "A keeper and a lamp.", None, Scope::FromHere)
        .unwrap();
    e.put_object(
        None,
        "Mira",
        "the keeper",
        picture(&e, "Mira"),
        false,
        None,
        None,
    )
    .unwrap();
    e.make_kind(yarner_engine::model::Kind::Movie).unwrap();
    e.set_settings(
        Settings {
            movie: yarner_engine::model::MovieSettings {
                min_minutes: 0.2,
                max_minutes: 0.3,
                ..Default::default()
            },
            ..Settings::default()
        },
        None,
    )
    .unwrap();
    let p = e.new_play("watch").unwrap();
    e.activate(&p);
    // The second clip being filmed, and the player put on it (as Edit does with the clip
    // on screen): the third clip's writing is now what's waited on.
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    let second = loop {
        assert!(
            std::time::Instant::now() < deadline,
            "the second clip never started filming"
        );
        let filming = e.with_graph(|g| {
            let f = film(g);
            f.get(1)
                .filter(|_| video_of(g, &f[0]).status == MediaStatus::Ready)
                .filter(|b| video_of(g, b).status == MediaStatus::Requested)
                .cloned()
        });
        if let Some(b) = filming
            && e.queue_for(None).await.iter().any(|j| !j.lined)
        {
            break b;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    };
    e.jump(&p, &second, None).unwrap();
    let _ = e.advance(&p, None);
    settle(&e).await;
    assert_eq!(mock.stats().paused, 0, "a clip being filmed was paused");
    // And no other story on the backend pauses one either.
    assert!(mock.stats().steady > 0, "no clip was marked never to pause");
}

/// A clip filmed again while the movie is still being written: the clips of its take
/// after it are filmed again too, while the writing goes on (2026-12-05 alpha: the take's
/// next clip and the next clip's writing cancelled each other every 5 s for 3 hours).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_retake_and_the_writing_both_get_their_turn() {
    let dir = tempfile::tempdir().unwrap();
    let inst = install(dir.path());
    inst.create_story("pw", b"{}").unwrap();
    let mock = MockThinfer::new(Timing {
        text: Duration::from_millis(1500),
        video: Duration::from_millis(400),
        ..Timing::instant()
    });
    mock.end_at(12);
    mock.take_submit(Duration::from_millis(1200));
    let e = open(&inst, mock.clone());
    e.set_prompt(STORY_PROMPT, "A keeper and a lamp.", None, Scope::FromHere)
        .unwrap();
    e.put_object(
        None,
        "Mira",
        "the keeper",
        picture(&e, "Mira"),
        false,
        None,
        None,
    )
    .unwrap();
    e.make_kind(yarner_engine::model::Kind::Movie).unwrap();
    e.set_settings(
        Settings {
            movie: yarner_engine::model::MovieSettings {
                min_minutes: 0.6,
                max_minutes: 1.0,
                take_clips: 3,
                ..Default::default()
            },
            ..Settings::default()
        },
        None,
    )
    .unwrap();
    let p = e.new_play("watch").unwrap();
    e.activate(&p);
    // Made in the background ("Make it"): the next clips' writing goes on throughout.
    e.set_fill(true);
    // A take's first two clips filmed, the movie still being written.
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    let (first, second) = loop {
        assert!(std::time::Instant::now() < deadline, "no take of two clips");
        let got = e.with_graph(|g| {
            let f = film(g);
            (f.len() >= 2
                && g.beats[&f[1]].clip.as_ref().unwrap().join == Join::Continue
                && video_of(g, &f[0]).status == MediaStatus::Ready
                && video_of(g, &f[1]).status == MediaStatus::Ready)
                .then(|| (video_of(g, &f[0]).id.clone(), video_of(g, &f[1]).id.clone()))
        });
        if let Some(x) = got {
            break x;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    };
    let tries = |m: &str| e.with_graph(|g| g.media[m].made.tries);
    let t2 = tries(&second);
    e.retry_media(&first, None).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(40);
    while tries(&second) == t2 || e.with_graph(|g| g.media[&second].made.redo.is_some()) {
        assert!(
            std::time::Instant::now() < deadline,
            "the take's next clip was never filmed again ({} jobs cancelled)",
            mock.stats().cancelled
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    settle(&e).await;
}

#[test]
fn a_videos_length_is_read_from_its_file() {
    let v = yarner_testkit::video::mp4(60, 16, 16, 24, 0);
    let secs = yarner_engine::movie::mp4_secs(&v).expect("an mp4");
    assert!((secs - 2.5).abs() < 0.05, "{secs}");
    assert_eq!(yarner_engine::movie::mp4_secs(b"not a video"), None);
}

/// Whatever the watcher and author do while a movie is made (retakes, rewrites, cuts,
/// going back, jumping, failures, pausing), a watcher waiting on the next clip always
/// has something being made for it: never waiting with no work.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_waiting_watcher_always_has_work_under_way() {
    tokio::join!(chaos_watch(1, 80), chaos_watch(2, 80), chaos_watch(3, 80));
}

async fn chaos_watch(seed: u64, steps: usize) {
    let dir = tempfile::tempdir().unwrap();
    let inst = install(dir.path());
    inst.create_story("pw", b"{}").unwrap();
    let mock = MockThinfer::new(Timing {
        text: Duration::from_millis(10),
        image: Duration::from_millis(15),
        video: Duration::from_millis(30),
        audio: Duration::from_millis(5),
    });
    mock.end_at(10);
    let e = open(&inst, mock.clone());
    e.set_prompt(
        STORY_PROMPT,
        "A keeper finds the lamp signals something under the sea.",
        None,
        Scope::FromHere,
    )
    .unwrap();
    e.set_prompt(STYLE_PROMPT, "moody watercolor", None, Scope::FromHere)
        .unwrap();
    e.put_object(
        None,
        "Mira",
        "the keeper, green oilskin",
        picture(&e, "Mira"),
        true,
        None,
        None,
    )
    .unwrap();
    e.make_kind(yarner_engine::model::Kind::Movie).unwrap();
    e.set_settings(
        Settings {
            movie: yarner_engine::model::MovieSettings {
                min_minutes: 0.5,
                max_minutes: 1.0,
                take_clips: 3,
                ..Default::default()
            },
            ..Settings::default()
        },
        None,
    )
    .unwrap();
    let play = e.new_play("watch").unwrap();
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
        let here = e.play_view(&play).unwrap().beat.map(|b| b.id);
        let what = match (rnd(100), &here) {
            (0..=9, Some(_)) => {
                // A retake of a clip already filmed.
                let clip = e.with_graph(|g| {
                    let f = film(g);
                    let made: Vec<String> = f
                        .iter()
                        .filter_map(|b| match &g.beats[b].show {
                            Show::New { media } if g.media[media].status == MediaStatus::Ready => {
                                Some(media.clone())
                            }
                            _ => None,
                        })
                        .collect();
                    made.get(step % made.len().max(1)).cloned()
                });
                if let Some(m) = clip {
                    let _ = e.retry_media(&m, None);
                }
                "retake"
            }
            (10..=15, Some(_)) => {
                let _ = e.rerun(&play, None);
                "rewrite"
            }
            (16..=19, Some(_)) => {
                let _ = e.delete_from(&play, false);
                "delete after"
            }
            (20..=25, Some(_)) => {
                e.back(&play).unwrap();
                "back"
            }
            (26..=29, Some(_)) => {
                let to = e.with_graph(|g| {
                    let f = film(g);
                    f.get(step % f.len().max(1)).cloned()
                });
                if let Some(b) = to {
                    let _ = e.jump(&play, &b, None);
                }
                "jump"
            }
            (30..=34, _) => {
                mock.fail_media(1 + rnd(2) as u32);
                "failing clips"
            }
            (35..=37, _) => {
                paused = !paused;
                e.set_paused(paused);
                "pause toggle"
            }
            (38..=41, Some(h)) => {
                e.set_prompt(
                    yarner_engine::model::STEER_PROMPT,
                    &format!("the fog lifts ({step})"),
                    Some(h.clone()),
                    Scope::FromHere,
                )
                .unwrap();
                "steer"
            }
            _ => "watch on",
        };
        // At the end: back into the film somewhere (what's ahead may be remade).
        if matches!(
            e.play_view(&play).unwrap().beat.map(|b| b.next),
            Some(yarner_engine::view::NextView::End)
        ) {
            let to = e.with_graph(|g| {
                let f = film(g);
                f.get(rnd(f.len().max(1) as u64) as usize).cloned()
            });
            if let Some(b) = to {
                let _ = e.jump(&play, &b, None);
            }
        }
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        while let Ok(yarner_engine::Advance::Waiting) = e.advance(&play, None) {
            // What failed for good waits on the author.
            if e.problems().iter().any(|p| p.stopped) {
                if step % 2 == 0 {
                    e.retry_failed().unwrap();
                } else {
                    e.go_without_failed().unwrap();
                }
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
                    "seed {seed}: stalled {:?} after {what}: {s:?}",
                    t.elapsed()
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

/// A movie in one take being made, watched (nothing made yet).
fn one_take_movie(timing: Timing) -> (tempfile::TempDir, Arc<MockThinfer>, Engine, String) {
    let dir = tempfile::tempdir().unwrap();
    let inst = install(dir.path());
    inst.create_story("pw", b"{}").unwrap();
    let mock = MockThinfer::new(timing);
    mock.end_at(4);
    let e = open(&inst, mock.clone());
    e.set_prompt(STORY_PROMPT, "A keeper and a lamp.", None, Scope::FromHere)
        .unwrap();
    e.put_object(
        None,
        "Mira",
        "the keeper",
        picture(&e, "Mira"),
        false,
        None,
        None,
    )
    .unwrap();
    e.make_kind(yarner_engine::model::Kind::Movie).unwrap();
    e.set_settings(
        Settings {
            movie: yarner_engine::model::MovieSettings {
                min_minutes: 0.15,
                max_minutes: 0.25,
                take_clips: 10,
                ..Default::default()
            },
            ..Settings::default()
        },
        None,
    )
    .unwrap();
    let p = e.new_play("watch").unwrap();
    e.activate(&p);
    (dir, mock, e, p)
}

/// The take a clip was made carrying on from, and the take of the clip before now.
fn takes(g: &Graph, beat: &str) -> (Option<String>, Option<String>) {
    let m = video_of(g, beat);
    let sent = m.made.sent.as_ref().and_then(|s| s.after_take.clone());
    let before = m
        .after
        .as_ref()
        .map(|b| video_of(g, b))
        .filter(|v| v.status == MediaStatus::Ready)
        .map(|v| format!("{}#{}", v.id, v.made.tries));
    (sent, before)
}

/// A clip whose clip before failed is filmed from a fresh start; once that one is made
/// after all, it's filmed again carrying on from it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_clip_after_a_failed_one_is_retaken_once_that_one_is_made() {
    let (_dir, mock, e, p) = one_take_movie(Timing {
        video: Duration::from_millis(300),
        ..Timing::instant()
    });
    // Everything fails till the first clip is given up on (a failure lands as its job
    // ends: the next clip, started then, is past it).
    mock.fail_media(1000);
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    let (first, second) = loop {
        assert!(
            std::time::Instant::now() < deadline,
            "never got there: {:?}",
            e.with_graph(|g| film(g)
                .iter()
                .map(|b| {
                    let v = video_of(g, b);
                    (v.status, v.made.tries, v.after.is_some(), v.error.clone())
                })
                .collect::<Vec<_>>())
        );
        let at = e.with_graph(|g| {
            let f = film(g);
            let second = f.get(1)?;
            (video_of(g, &f[0]).status == MediaStatus::Failed
                && video_of(g, second).status == MediaStatus::Ready)
                .then(|| (f[0].clone(), second.clone()))
        });
        if let Some(x) = at {
            break x;
        }
        if e.with_graph(|g| {
            g.root
                .as_ref()
                .is_some_and(|r| video_of(g, r).status == MediaStatus::Failed)
        }) {
            mock.fail_media(0);
            e.go_without_failed().unwrap();
        }
        let _ = e.advance(&p, None);
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    e.with_graph(|g| {
        assert_eq!(
            video_of(g, &second).after.as_deref(),
            Some(first.as_str()),
            "the second clip carries the first one's take on"
        );
        assert_eq!(takes(g, &second), (None, None), "filmed from a fresh start");
    });
    let first_video = e.with_graph(|g| video_of(g, &first).id.clone());
    e.retry_media(&first_video, None).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    loop {
        assert!(
            std::time::Instant::now() < deadline,
            "never retaken from the first clip: {:?}",
            e.with_graph(|g| takes(g, &second))
        );
        let (sent, before) = e.with_graph(|g| takes(g, &second));
        if before.is_some() && sent == before {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// A clip being filmed when the clip before it is written again is stopped, and filmed
/// carrying on from the new take.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_clip_whose_clip_before_is_rewritten_is_filmed_from_the_new_take() {
    let (_dir, mock, e, p) = one_take_movie(Timing {
        video: Duration::from_millis(1500),
        ..Timing::instant()
    });
    // The second clip under way, carrying on from the first.
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    let (first, second) = loop {
        assert!(
            std::time::Instant::now() < deadline,
            "the second clip never started filming"
        );
        let filming = e.with_graph(|g| {
            let f = film(g);
            f.get(1)
                .filter(|_| video_of(g, &f[0]).status == MediaStatus::Ready)
                .filter(|b| video_of(g, b).status == MediaStatus::Requested)
                .map(|b| (f[0].clone(), b.clone()))
        });
        if let Some(x) = filming
            && e.queue_for(None)
                .await
                .iter()
                .any(|j| j.running && j.kind == Some(yarner_engine::backend::JobKind::Video))
        {
            break x;
        }
        let _ = e.advance(&p, None);
        tokio::time::sleep(Duration::from_millis(5)).await;
    };
    let before = mock.stats().cancelled_media;
    e.jump(&p, &first, None).unwrap();
    e.rerun(&p, None).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    loop {
        assert!(
            std::time::Instant::now() < deadline,
            "never filmed from the new take: {:?}",
            e.with_graph(|g| takes(g, &second))
        );
        let done = e.with_graph(|g| {
            let (sent, now) = takes(g, &second);
            g.beats[&first].epoch > 0
                && video_of(g, &second).status == MediaStatus::Ready
                && now.is_some()
                && sent == now
        });
        if done {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        mock.stats().cancelled_media > before,
        "the clip went on filming from the old take"
    );
}
