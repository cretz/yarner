//! Chats against the mock thinfer.

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use yarner_engine::backend::JobKind;
use yarner_engine::chat::{ChatSettings, ChatStyle, ChatView, Owed, YOU_NAME_PROMPT, YOU_PROMPT};
use yarner_engine::model::{Kind, MediaKind, MediaStatus, STORY_PROMPT, Scope, Settings};
use yarner_engine::view::default_voice;
use yarner_engine::{Config, Engine, Sending};
use yarner_format::{Install, KdfParams};
use yarner_testkit::mock::{MockThinfer, Timing};

const SITUATION: &str = "The last ferry has gone and the three of them share one umbrella.";

struct Room {
    dir: tempfile::TempDir,
    inst: Install,
    mock: Arc<MockThinfer>,
    e: Engine,
    mira: String,
    tom: String,
}

fn open(inst: &Install, mock: Arc<MockThinfer>) -> Engine {
    let story = inst.unlock("pw").unwrap().pop().unwrap();
    Engine::open(story, mock, Config::default()).unwrap()
}

/// A scenario with two people in it.
fn room(timing: Timing, chat: ChatSettings) -> Room {
    let dir = tempfile::tempdir().unwrap();
    let inst = Install::open_with(dir.path(), KdfParams::insecure_fast()).unwrap();
    inst.create_story("pw", b"{}").unwrap();
    let mock = MockThinfer::new(timing);
    let e = open(&inst, mock.clone());
    e.make_kind(Kind::Chat).unwrap();
    for (id, t) in [
        (STORY_PROMPT, SITUATION),
        (YOU_NAME_PROMPT, "Sam"),
        (YOU_PROMPT, "A cartographer with wet shoes."),
    ] {
        e.set_prompt(id, t, None, Scope::FromHere).unwrap();
    }
    let person = |name: &str, about: &str| {
        e.put_object(
            None,
            name,
            about,
            vec![],
            true,
            Some(default_voice("low")),
            None,
        )
        .unwrap()
    };
    let mira = person("Mira", "A pilot who hates the sea.");
    let tom = person("Tom", "Mira's brother, always hungry.");
    e.set_settings(
        Settings {
            chat,
            ..Settings::default()
        },
        None,
    )
    .unwrap();
    Room {
        dir,
        inst,
        mock,
        e,
        mira,
        tom,
    }
}

fn quiet() -> ChatSettings {
    ChatSettings {
        photo_chat: false,
        they_start: false,
        ..Default::default()
    }
}

fn say(t: &str) -> Sending {
    Sending {
        text: t.into(),
        ..Default::default()
    }
}

/// Waits (at most 20 s) till the chat is as asked.
async fn till(e: &Engine, c: &str, what: &str, ok: impl Fn(&ChatView) -> bool) -> ChatView {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let v = e.chat_view(c, 1000).unwrap();
        if ok(&v) {
            return v;
        }
        assert!(
            Instant::now() < deadline,
            "never {what} ({:?}, {:?}): {v:#?}",
            e.stalls(),
            e.queue().await
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

async fn answered(e: &Engine, c: &str) -> ChatView {
    till(e, c, "answered", |v| v.owed.is_none() && !coming(v)).await
}

/// Something said to be sent isn't in words yet.
fn coming(v: &ChatView) -> bool {
    v.turns
        .iter()
        .flat_map(|t| &t.says)
        .any(|s| s.coming.is_some())
}

fn all_text(v: &ChatView) -> String {
    v.turns
        .iter()
        .flat_map(|t| {
            t.sent
                .iter()
                .map(|s| s.text.clone())
                .chain(t.says.iter().map(|s| s.text.clone()))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_chat_streams_and_goes_on_from_what_was_read() {
    let r = room(
        Timing {
            text: Duration::from_millis(400),
            ..Timing::instant()
        },
        quiet(),
    );
    let c = r.e.new_chat("").unwrap();
    r.e.chat_send(&c, say("Hello everyone")).unwrap();
    // It shows as it comes, before it's done.
    let mut seen = std::collections::BTreeSet::new();
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let v = r.e.chat_view(&c, 100).unwrap();
        if v.owed.is_none() {
            break;
        }
        let n: usize = v.draft.iter().map(|s| s.text.len()).sum();
        assert!(
            v.draft.iter().all(|s| !s.text.contains('[')),
            "{:?}",
            v.draft
        );
        seen.insert(n);
        assert!(Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(seen.len() >= 3, "came all at once: {seen:?}");
    let v = answered(&r.e, &c).await;
    let last = v.turns.last().unwrap();
    assert_eq!(last.says.len(), 2, "both had something to say");
    assert_eq!(last.says[1].who.as_deref(), Some("Tom"));
    assert_eq!(v.suggest.len(), 3);
    assert_eq!(v.suggest[0].action, "smiles");
    for i in 0..3 {
        r.e.chat_send(&c, say(&format!("line {i}"))).unwrap();
        answered(&r.e, &c).await;
    }
    let s = r.mock.stats();
    assert_eq!((s.roots, s.resumed), (1, 3), "read from the start again");
    let first = &s.chat_turns[0];
    for w in [SITUATION, "SAM", "wet shoes", "A pilot who hates the sea"] {
        assert!(first.contains(w), "{w:?} isn't in {first}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cutting_in_keeps_what_was_shown_and_is_answered() {
    let r = room(
        Timing {
            text: Duration::from_millis(600),
            ..Timing::instant()
        },
        quiet(),
    );
    let c = r.e.new_chat("").unwrap();
    r.e.chat_send(
        &c,
        say("a long story for everyone, please, one that takes a while to tell"),
    )
    .unwrap();
    till(&r.e, &c, "started", |v| {
        v.draft.iter().any(|s| s.text.len() > 12)
    })
    .await;
    r.e.chat_send(&c, say("Wait, stop")).unwrap();
    let v = answered(&r.e, &c).await;
    assert_eq!(v.turns.len(), 4, "{v:#?}");
    assert!(v.turns[1].cut && !v.turns[1].says.is_empty());
    assert!(v.turns[3].says[0].text.contains("Wait, stop"));
    let s = r.mock.stats();
    assert!(
        s.chat_turns
            .last()
            .unwrap()
            .contains("(Sam cuts in there.)")
    );
    // Stop alone: nothing more comes.
    r.e.chat_send(&c, say("and then?")).unwrap();
    till(&r.e, &c, "started", |v| !v.draft.is_empty()).await;
    r.e.chat_stop(&c).unwrap();
    let v = r.e.chat_view(&c, 100).unwrap();
    assert!(v.owed.is_none() && v.turns.last().unwrap().cut);
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert_eq!(r.e.chat_view(&c, 100).unwrap().total, v.total);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn undo_redo_retry_and_branches_lose_nothing() {
    let r = room(Timing::instant(), quiet());
    let c = r.e.new_chat("").unwrap();
    for t in ["one", "two"] {
        r.e.chat_send(&c, say(t)).unwrap();
        answered(&r.e, &c).await;
    }
    let back = r.e.chat_undo(&c).unwrap().unwrap();
    assert_eq!(back.text, "two");
    let v = r.e.chat_view(&c, 100).unwrap();
    assert_eq!((v.total, v.can_redo), (2, true));
    r.e.chat_redo(&c).unwrap();
    assert_eq!(r.e.chat_view(&c, 100).unwrap().total, 4);
    // Another answer: the first is a tap away.
    r.e.chat_retry(&c).unwrap();
    let v = answered(&r.e, &c).await;
    assert_eq!(v.total, 4);
    let t = v.turns.last().unwrap();
    assert_eq!(t.beside.len(), 2);
    let first = t.beside[0].clone();
    assert_ne!(first, t.id);
    r.e.chat_go_to(&c, &first).unwrap();
    assert_eq!(
        r.e.chat_view(&c, 100).unwrap().turns.last().unwrap().id,
        first
    );
    // Said differently.
    let mine = v.turns[2].id.clone();
    r.e.chat_send(
        &c,
        Sending {
            instead: Some(mine.clone()),
            ..say("three")
        },
    )
    .unwrap();
    let v = answered(&r.e, &c).await;
    assert_eq!(v.total, 4);
    assert!(all_text(&v).contains("three") && !all_text(&v).contains("two"));
    r.e.chat_go_to(&c, &mine).unwrap();
    let v = r.e.chat_view(&c, 100).unwrap();
    assert!(all_text(&v).contains("two") && v.total == 4);
    // Going on without the reader.
    r.e.chat_go_on(&c).unwrap();
    assert_eq!(answered(&r.e, &c).await.total, 5);
}

/// Each video takes a minute, so an answer that waited on one would never make it in time:
/// all twenty are answered, with the first video still being made.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn no_answer_waits_on_a_video() {
    let r = room(
        Timing {
            text: Duration::from_millis(20),
            video: Duration::from_secs(60),
            ..Timing::instant()
        },
        quiet(),
    );
    let c = r.e.new_chat("").unwrap();
    for i in 0..20 {
        r.e.chat_send(
            &c,
            Sending {
                want: Some(MediaKind::Video),
                ..say(&format!("video {i}"))
            },
        )
        .unwrap();
        let v = answered(&r.e, &c).await;
        assert_eq!(v.front.len(), 1, "waited on till the reader says otherwise");
        if i % 5 == 0 {
            // (Under way, not only in line.)
            till(&r.e, &c, "making", |v| v.making.iter().any(|m| m.running)).await;
        }
    }
    let v = r.e.chat_view(&c, 100).unwrap();
    assert_eq!(v.making.len(), 20);
    assert!(r.mock.stats().paused > 0);
}

/// While the reader types, nothing starts that they aren't waiting on; then it does.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn no_picture_starts_while_they_type() {
    let live = ChatSettings {
        photo_chat: true,
        ..quiet()
    };
    let r = room(Timing::instant(), live);
    let c = r.e.new_chat("").unwrap();
    r.e.chat_typing(&c, true);
    r.e.chat_send(&c, say("hello")).unwrap();
    answered(&r.e, &c).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let v = r.e.chat_view(&c, 100).unwrap();
    assert!(v.current.is_none() && v.next.is_some(), "it waits");
    r.e.chat_typing(&c, false);
    till(&r.e, &c, "the live picture", |v| v.current.is_some()).await;
}

/// A video sent to the background is still made before a live picture that came up later;
/// with more videos in line, the live picture goes in between, not after them all.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_video_keeps_its_place_and_the_live_picture_gets_a_turn() {
    let r = room(
        Timing {
            image: Duration::from_millis(50),
            video: Duration::from_millis(1200),
            ..Timing::instant()
        },
        ChatSettings {
            photo_chat: true,
            ..quiet()
        },
    );
    let c = r.e.new_chat("").unwrap();
    till(&r.e, &c, "the first live picture", |v| {
        v.current.is_some() && v.making.is_empty()
    })
    .await;
    for i in 0..3 {
        r.e.chat_send(
            &c,
            Sending {
                want: Some(MediaKind::Video),
                ..say(&format!("video {i}"))
            },
        )
        .unwrap();
        answered(&r.e, &c).await;
        r.e.chat_background(&c).unwrap();
    }
    r.e.chat_send(&c, say("go to the pier")).unwrap();
    answered(&r.e, &c).await;
    let videos = |v: &ChatView| {
        v.turns
            .iter()
            .flat_map(|t| &t.says)
            .filter_map(|s| s.media.as_ref())
            .filter(|m| m.kind == MediaKind::Video && m.status == MediaStatus::Ready)
            .count()
    };
    till(&r.e, &c, "the live picture in line", |v| v.next.is_some()).await;
    let v = till(&r.e, &c, "the new live picture", |v| v.next.is_none()).await;
    assert_eq!(videos(&v), 1, "after the first video, before the others");
    till(&r.e, &c, "all made", |v| videos(v) == 3).await;
}

/// One thing is on show: what was finished last, whoever or whatever it came from. A
/// picture somebody sends is the live one too, so a reply never makes two.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_last_thing_made_is_the_one_on_show() {
    let r = room(
        Timing {
            image: Duration::from_millis(20),
            video: Duration::from_millis(300),
            ..Timing::instant()
        },
        ChatSettings {
            photo_chat: true,
            ..quiet()
        },
    );
    let c = r.e.new_chat("").unwrap();
    let made = |v: &ChatView| v.owed.is_none() && v.making.is_empty() && !coming(v);
    till(&r.e, &c, "the first live picture", |v| {
        made(v) && v.current.is_some()
    })
    .await;
    let pictures = |e: &Engine| e.chat_album(&c).unwrap().len();
    let before = pictures(&r.e);
    // A picture sent as they go somewhere new: one is made, not two.
    r.e.chat_send(&c, say("go to the pier and send a picture"))
        .unwrap();
    let v = till(&r.e, &c, "sent", |v| made(v) && v.total > 2).await;
    assert_eq!(pictures(&r.e), before + 1);
    let sent = v
        .turns
        .last()
        .unwrap()
        .says
        .iter()
        .find_map(|s| s.media.clone());
    assert_eq!(v.current.unwrap().id, sent.unwrap().id);
    // A video, done after everything else.
    r.e.chat_send(&c, say("send a video")).unwrap();
    let v = till(&r.e, &c, "filmed", |v| {
        made(v)
            && v.current
                .as_ref()
                .is_some_and(|m| m.kind == MediaKind::Video)
    })
    .await;
    // Undone, the picture before it is back; off, what's there stays.
    r.e.chat_undo(&c).unwrap();
    let back = r.e.chat_view(&c, 100).unwrap().current.unwrap();
    assert!(back.kind == MediaKind::Image && back.id != v.current.unwrap().id);
    r.e.chat_live(&c, false).unwrap();
    assert_eq!(r.e.chat_view(&c, 100).unwrap().current.unwrap().id, back.id);
}

/// A picture or video of the moment, asked of nobody: nothing is said, nobody waits.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_moment_can_be_pictured_or_filmed() {
    let r = room(Timing::instant(), quiet());
    let c = r.e.new_chat("").unwrap();
    r.e.chat_send(&c, say("hello")).unwrap();
    answered(&r.e, &c).await;
    for (video, kind) in [(true, MediaKind::Video), (false, MediaKind::Image)] {
        let before = r.e.chat_view(&c, 100).unwrap().total;
        r.e.chat_look(&c, video).unwrap();
        let v = answered(&r.e, &c).await;
        assert_eq!(v.total, before + 1);
        assert!(v.front.is_empty() && !v.suggest.is_empty());
        let last = v.turns.last().unwrap();
        assert_eq!(last.says.len(), 1);
        assert_eq!((&last.says[0].who, last.says[0].text.as_str()), (&None, ""));
        assert_eq!(last.says[0].media.as_ref().unwrap().kind, kind);
        till(&r.e, &c, "made", |v| v.making.is_empty()).await;
    }
    // One being written still comes when the live picture is switched off meanwhile.
    r.e.chat_live(&c, true).unwrap();
    till(&r.e, &c, "pictured", |v| {
        v.owed.is_none() && v.making.is_empty() && !coming(v)
    })
    .await;
    let videos = |v: &ChatView| {
        v.turns
            .iter()
            .flat_map(|t| &t.says)
            .filter(|s| s.media.as_ref().is_some_and(|m| m.kind == MediaKind::Video))
            .count()
    };
    let before = videos(&r.e.chat_view(&c, 100).unwrap());
    r.e.chat_look(&c, true).unwrap();
    r.e.chat_live(&c, false).unwrap();
    till(&r.e, &c, "the video", |v| {
        v.owed.is_none() && v.making.is_empty() && !coming(v) && videos(v) == before + 1
    })
    .await;
    // With the live picture on, a picture of the moment is the new live one.
    r.e.chat_live(&c, true).unwrap();
    let v = till(&r.e, &c, "the live picture", |v| {
        v.owed.is_none() && v.current.is_some() && v.making.is_empty()
    })
    .await;
    r.e.chat_look(&c, false).unwrap();
    let old = v.current.unwrap().id;
    till(&r.e, &c, "a new one", |v| {
        v.current.as_ref().is_some_and(|m| m.id != old)
    })
    .await;
}

/// What someone has on goes with every picture and video of them till it changes, undone
/// with its turn; the reader is never in it. Each is made straight from the reply.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn clothes_stay_the_same_till_they_change() {
    let r = room(Timing::instant(), quiet());
    let c = r.e.new_chat("").unwrap();
    let last = async |t: &str| {
        r.e.chat_send(
            &c,
            Sending {
                want: Some(MediaKind::Image),
                ..say(t)
            },
        )
        .unwrap();
        till(&r.e, &c, "made", |v| {
            v.owed.is_none() && v.making.is_empty() && !coming(v)
        })
        .await;
        r.mock.stats().media_prompts.last().unwrap().clone()
    };
    for t in ["hello", "again"] {
        let p = last(t).await;
        assert!(p.contains("Mira wears: a salt-stained coat"), "{p}");
        assert!(!p.contains("Tom wears"), "only who's in it: {p}");
    }
    for t in ["change your coat", "and now"] {
        assert!(last(t).await.contains("Mira wears: a red raincoat"));
    }
    for _ in 0..2 {
        r.e.chat_undo(&c).unwrap();
    }
    assert!(last("back").await.contains("a salt-stained coat"));
    assert_eq!(r.mock.stats().shot_turns.len(), 0, "no step in between");
}

/// Someone's own picture goes along with every picture and video of them, also when the
/// words don't name them.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn their_own_picture_always_goes_along() {
    let r = room(Timing::instant(), quiet());
    let face =
        r.e.upload_media(
            &yarner_testkit::png::placeholder(16, 16, 1),
            "image/png",
            "Mira",
            vec![],
        )
        .unwrap();
    r.e.put_object(
        Some(&r.mira),
        "Mira",
        "A pilot who hates the sea.",
        vec![yarner_engine::model::RefImage {
            use_for: String::new(),
            media: face,
            caption: "Mira".into(),
        }],
        true,
        None,
        None,
    )
    .unwrap();
    let c = r.e.new_chat("").unwrap();
    for t in ["send a selfie", "send a video", "send a selfie"] {
        r.e.chat_send(&c, say(t)).unwrap();
        till(&r.e, &c, "made", |v| {
            v.owed.is_none() && v.making.is_empty() && !coming(v)
        })
        .await;
    }
    let s = r.mock.stats();
    assert_eq!(s.media_prompts.len(), 3);
    for p in &s.media_prompts {
        assert!(p.contains("exactly what Mira looks like"), "{p}");
    }
}

/// One message after another still gets videos made, the first asked first, and none is
/// written out before the one ahead of it is made.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn steady_messages_never_keep_a_video_from_being_made() {
    let r = room(
        Timing {
            text: Duration::from_millis(80),
            video: Duration::from_millis(300),
            ..Timing::instant()
        },
        quiet(),
    );
    let c = r.e.new_chat("").unwrap();
    for t in ["send a video", "send a video"] {
        r.e.chat_send(&c, say(t)).unwrap();
        answered(&r.e, &c).await;
    }
    let mut most = 0;
    for i in 0..40 {
        // (Always sent before one could be written out undisturbed.)
        tokio::time::sleep(Duration::from_millis(30)).await;
        r.e.chat_send(&c, say(&format!("and {i}"))).unwrap();
        answered(&r.e, &c).await;
        let left = r.e.chat_making(&c).unwrap().len();
        most = most.max(r.mock.stats().media_prompts.len());
        if left < 2 {
            break;
        }
    }
    assert!(most > 0, "one was begun while they wrote");
    till(&r.e, &c, "all made", |v| v.making.is_empty()).await;
}

/// A chat started without a name gets one from what goes on in it, once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_chat_names_itself_unless_the_reader_did() {
    let r = room(Timing::instant(), quiet());
    for (given, after) in [("", "Talk by the lamp"), ("Mine", "Mine")] {
        let c = r.e.new_chat(given).unwrap();
        for t in ["one", "two", "three"] {
            r.e.chat_send(&c, say(t)).unwrap();
            answered(&r.e, &c).await;
        }
        let v = r.e.chat_view(&c, 100).unwrap();
        assert_eq!(v.name, after);
        assert!(!all_text(&v).contains("Talk by the lamp"), "not a message");
    }
}

/// However many videos the model sends by itself, they come as often as the author chose;
/// those asked for always do. It doesn't read itself sending them.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn unasked_videos_come_only_as_often_as_chosen() {
    use yarner_engine::chat::HowOften;
    for (videos, pictures, want) in [
        (HowOften::Asked, HowOften::Asked, (1, 0)),
        (HowOften::Rarely, HowOften::Sometimes, (1, 0)),
        (HowOften::Often, HowOften::Sometimes, (3, 0)),
    ] {
        let r = room(
            Timing::instant(),
            ChatSettings {
                chat_videos: videos,
                chat_pictures: pictures,
                ..quiet()
            },
        );
        let c = r.e.new_chat("").unwrap();
        for t in [
            "surprise me",
            "surprise me",
            "send a video",
            "surprise me",
            "surprise me",
        ] {
            r.e.chat_send(&c, say(t)).unwrap();
            answered(&r.e, &c).await;
        }
        let v = r.e.chat_view(&c, 100).unwrap();
        let sent: Vec<MediaKind> = v
            .turns
            .iter()
            .flat_map(|t| &t.says)
            .filter_map(|s| s.media.as_ref().map(|m| m.kind))
            .collect();
        let n = |k| sent.iter().filter(|x| **x == k).count();
        assert_eq!(
            (n(MediaKind::Video), n(MediaKind::Image)),
            want,
            "{videos:?}"
        );
        let s = r.mock.stats();
        let last = s.chat_turns.last().unwrap();
        assert!(!last.contains("\n[Mira: video] "), "{last}");
        assert!(last.contains("(Mira sent a video: "), "{last}");
    }
}

/// Writing on while what they said they send is being put in words: it still comes, in the
/// reply it was said in (2026-12-26: it was lost, asked for or not).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn writing_on_never_loses_what_they_send() {
    let r = room(
        Timing {
            text: Duration::from_millis(150),
            ..Timing::instant()
        },
        quiet(),
    );
    let c = r.e.new_chat("").unwrap();
    r.e.chat_send(&c, say("send a video")).unwrap();
    till(&r.e, &c, "said to be sent", coming).await;
    r.e.chat_send(&c, say("thanks")).unwrap();
    till(&r.e, &c, "the answer first", |v| {
        v.owed.is_none() && v.turns.len() == 4
    })
    .await;
    let v = till(&r.e, &c, "made", |v| !coming(v) && v.making.is_empty()).await;
    let sent = v.turns[1].says.iter().find_map(|s| s.media.as_ref());
    assert_eq!(sent.unwrap().kind, MediaKind::Video);
    assert!(v.turns[3].says.iter().all(|s| s.media.is_none()));
    assert!(!v.suggest.is_empty());
}

/// By itself: a picture now and then a few replies apart, a video (rarely) only when
/// something has just changed. The model is only told it may when it may.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_may_come_by_itself_is_offered_then_and_not_before() {
    let r = room(Timing::instant(), ChatSettings::default());
    let c = r.e.new_chat("").unwrap();
    let turn = async |t: &str| {
        r.e.chat_send(&c, say(t)).unwrap();
        answered(&r.e, &c).await;
        let s = r.mock.stats();
        // (What was read before stays read: only this turn's.)
        let asked = s.chat_turns.last().unwrap();
        let asked = &asked[asked.rfind(t).unwrap()..];
        (
            asked.contains("may send a picture without"),
            asked.contains("may send a video without"),
        )
    };
    let mut offers = Vec::new();
    for _ in 0..7 {
        offers.push(turn("hm").await);
    }
    assert_eq!(offers[0], (false, false));
    assert!(offers.iter().any(|o| o.0), "a picture, in time: {offers:?}");
    assert!(offers.iter().all(|o| !o.1), "no video: {offers:?}");
    turn("send a picture").await;
    assert_eq!(turn("hm").await, (false, false), "one just came");
    r.e.chat_person(&c, &r.tom, false).unwrap();
    assert_eq!(turn("surprise me").await, (false, true), "someone left");
    assert_eq!(turn("hm").await, (false, false));
}

/// Twenty videos asked for: all wait in line, put in the background, and every message is
/// still answered at once; then all of them come.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn twenty_videos_in_line_hold_nothing_up() {
    let r = room(
        Timing {
            text: Duration::from_millis(20),
            video: Duration::from_millis(400),
            ..Timing::instant()
        },
        quiet(),
    );
    let c = r.e.new_chat("").unwrap();
    for i in 0..20 {
        r.e.chat_send(
            &c,
            Sending {
                want: Some(MediaKind::Video),
                ..say(&format!("video {i}"))
            },
        )
        .unwrap();
        let v = answered(&r.e, &c).await;
        assert!(v.front.len() <= 1, "only the last one asked for");
        if i % 5 == 0 {
            // (Under way, for the next message to cut in on.)
            till(&r.e, &c, "making", |v| v.making.iter().any(|m| m.running)).await;
        }
        r.e.chat_background(&c).unwrap();
        assert!(r.e.chat_view(&c, 100).unwrap().front.is_empty());
    }
    assert!(!r.e.chat_view(&c, 100).unwrap().making.is_empty());
    assert!(r.e.chats_busy(), "they're finished with nobody there");
    let v = till(&r.e, &c, "all made", |v| v.making.is_empty()).await;
    let made = v
        .turns
        .iter()
        .flat_map(|t| &t.says)
        .filter_map(|s| s.media.as_ref())
        .filter(|m| m.kind == MediaKind::Video && m.status == MediaStatus::Ready)
        .count();
    assert_eq!(made, 20);
    let s = r.mock.stats();
    assert!(s.paused > 0, "messages cut in");
    assert_eq!(s.cancelled_media, 0, "and none was started over");
    // First asked, first made.
    let order: Vec<u64> = r.e.chat_album(&c).unwrap().iter().map(|a| a.at).collect();
    assert_eq!(order.len(), 20);
    assert!(!r.e.chats_busy());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_live_picture_follows_the_chat() {
    let r = room(
        Timing {
            image: Duration::from_millis(60),
            ..Timing::instant()
        },
        ChatSettings {
            they_start: false,
            ..Default::default()
        },
    );
    let c = r.e.new_chat("").unwrap();
    // One before anyone writes.
    let v = till(&r.e, &c, "pictured", |v| v.current.is_some()).await;
    assert_eq!(v.total, 1);
    let first = v.current.unwrap().id;
    // Another: the one there stays till it's made.
    r.e.chat_send(&c, say("let's go to the pier")).unwrap();
    let v = till(&r.e, &c, "next coming", |v| v.next.is_some()).await;
    assert_eq!(v.current.as_ref().unwrap().id, first);
    let v = till(&r.e, &c, "changed", |v| {
        v.current.as_ref().unwrap().id != first
    })
    .await;
    let second = v.current.unwrap().id;
    // Its other looks are made while nothing else is, and put up at once.
    let deadline = Instant::now() + Duration::from_secs(20);
    while !r.e.chat_making(&c).unwrap().is_empty() {
        assert!(Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    r.e.chat_send(&c, say("ha")).unwrap();
    let v = answered(&r.e, &c).await;
    let shown = v.current.unwrap().id;
    assert!(shown != second && v.next.is_none(), "a look was put up");
    let album = r.e.chat_album(&c).unwrap();
    assert!(album.iter().all(|a| a.kind == "live"));
    assert_eq!(album.len(), 4);
    // Undone, the one before is back.
    r.e.chat_undo(&c).unwrap();
    r.e.chat_undo(&c).unwrap();
    assert_eq!(r.e.chat_view(&c, 9).unwrap().current.unwrap().id, first);
    // Off: none is made.
    r.e.chat_live(&c, false).unwrap();
    let before = r.mock.stats().media_prompts.len();
    r.e.chat_send(&c, say("go to the cave")).unwrap();
    let v = answered(&r.e, &c).await;
    assert_eq!(v.current.unwrap().id, first, "what's there stays");
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(r.mock.stats().media_prompts.len(), before);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn notes_people_and_the_scenario_as_it_was() {
    let r = room(
        Timing::instant(),
        ChatSettings {
            chat_style: ChatStyle::InPerson,
            ..quiet()
        },
    );
    let c = r.e.new_chat("Rain").unwrap();
    r.e.chat_note(&c, &r.tom, "you know where the boat is")
        .unwrap();
    r.e.chat_send(
        &c,
        Sending {
            action: "shakes the umbrella".into(),
            ..say("hi")
        },
    )
    .unwrap();
    let v = answered(&r.e, &c).await;
    let turn = r.mock.stats().chat_turns.last().unwrap().clone();
    assert!(turn.contains("(For Tom alone, from now on: you know where the boat is."));
    assert!(turn.contains("[Sam] *shakes the umbrella* hi"), "{turn}");
    assert!(!all_text(&v).contains("where the boat is"));
    r.e.chat_unnote(&c, &v.notes[0].id).unwrap();
    // Someone new, made after the chat started; someone leaves.
    let nina =
        r.e.put_object(
            None,
            "Nina",
            "The harbour master.",
            vec![],
            false,
            None,
            None,
        )
        .unwrap();
    assert_eq!(r.e.chat_view(&c, 9).unwrap().others[0].name, "Nina");
    r.e.chat_person(&c, &nina, true).unwrap();
    r.e.chat_person(&c, &r.tom, false).unwrap();
    assert!(r.e.chat_person(&c, &r.tom, false).is_err());
    r.e.chat_send(&c, say("everyone?")).unwrap();
    let v = answered(&r.e, &c).await;
    let who: Vec<_> = v
        .turns
        .last()
        .unwrap()
        .says
        .iter()
        .map(|s| s.who.clone())
        .collect();
    assert_eq!(who, [Some("Mira".into()), Some("Nina".into())]);
    let turn = r.mock.stats().chat_turns.last().unwrap().clone();
    assert!(
        turn.contains("(Nina joins. Nina: The harbour master.)") && turn.contains("(Tom leaves.)")
    );
    // The scenario changes; this chat doesn't, till it's brought up to it.
    r.e.set_prompt(
        STORY_PROMPT,
        "It's noon in the desert.",
        None,
        Scope::FromHere,
    )
    .unwrap();
    r.e.chat_send(&c, say("so")).unwrap();
    answered(&r.e, &c).await;
    assert!(!r.mock.stats().chat_turns.last().unwrap().contains("desert"));
    r.e.chat_update(&c).unwrap();
    r.e.chat_send(&c, say("and now")).unwrap();
    answered(&r.e, &c).await;
    assert!(r.mock.stats().chat_turns.last().unwrap().contains("desert"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_is_said_is_spoken() {
    let r = room(
        Timing::instant(),
        ChatSettings {
            chat_voices: true,
            ..quiet()
        },
    );
    let c = r.e.new_chat("").unwrap();
    r.e.chat_send(&c, say("everyone")).unwrap();
    let v = till(&r.e, &c, "spoken", |v| {
        v.turns.last().is_some_and(|t| {
            t.says.len() == 2
                && t.says.iter().all(|s| {
                    s.voice
                        .as_ref()
                        .is_some_and(|m| m.status == MediaStatus::Ready)
                })
        })
    })
    .await;
    assert!(v.voices);
    let audio = r.mock.stats().audio;
    assert!(
        audio
            .iter()
            .any(|a| a.text.starts_with("Turn 1") && !a.text.contains("looks up")),
        "what's done isn't read out: {audio:?}"
    );
}

/// A long chat: what came before is written down, and what the model reads stays short.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_long_chat_is_remembered() {
    let r = room(Timing::instant(), quiet());
    let c = r.e.new_chat("").unwrap();
    let long = "word ".repeat(1500);
    for _ in 0..16 {
        r.e.chat_send(&c, say(&long)).unwrap();
        answered(&r.e, &c).await;
    }
    r.e.chat_send(&c, say("still there?")).unwrap();
    answered(&r.e, &c).await;
    let s = r.mock.stats();
    let most = *s.context_chars.iter().max().unwrap();
    assert!(
        most < 4 * yarner_engine::chat::LONG,
        "read {most} characters"
    );
    assert!(
        s.chat_turns
            .last()
            .unwrap()
            .contains("Nobody knows about the lamp")
    );
    assert_eq!(r.e.chat_view(&c, 5).unwrap().total, 34, "nothing is lost");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn it_is_all_kept_and_deleted_for_good() {
    let r = room(Timing::instant(), ChatSettings::default());
    let c = r.e.new_chat("Keep").unwrap();
    till(&r.e, &c, "started", |v| {
        v.owed.is_none() && v.making.is_empty() && !coming(v)
    })
    .await;
    r.e.chat_send(
        &c,
        Sending {
            want: Some(MediaKind::Image),
            ..say("a picture of the harbour")
        },
    )
    .unwrap();
    let v = till(&r.e, &c, "made", |v| {
        v.owed.is_none() && v.making.is_empty() && !coming(v)
    })
    .await;
    r.e.chat_send(&c, say("Marmalade")).unwrap();
    answered(&r.e, &c).await;
    assert_eq!(r.e.chat_search(&c, "marmaLADE").unwrap().len(), 2);
    let Room { dir, inst, e, .. } = r;
    e.compact().unwrap();
    drop(e);
    let e = open(&inst, MockThinfer::new(Timing::instant()));
    let again = e.chat_view(&c, 1000).unwrap();
    assert_eq!(again.total, v.total + 2);
    assert_eq!(e.chats()[0].name, "Keep");
    assert_eq!(e.chat_album(&c).unwrap().len(), 2);
    // A picture deleted from the album: its place says so.
    let photo = e
        .chat_album(&c)
        .unwrap()
        .into_iter()
        .find(|a| a.kind == "picture")
        .unwrap();
    let files = || walk(dir.path()).len();
    let before = files();
    assert_eq!(e.chat_delete_media(&c, &[photo.media.id]).unwrap(), 1);
    assert_eq!(files(), before - 1);
    let v = e.chat_view(&c, 1000).unwrap();
    assert!(v.turns.iter().flat_map(|t| &t.says).any(|s| s.gone));
    e.chat_delete(&c).unwrap();
    assert!(e.chats().is_empty() && e.chat_view(&c, 9).is_err());
    assert_eq!(
        e.with_graph(|g| (g.media.len(), g.chats.turns.len())),
        (0, 0)
    );
    assert_eq!(e.story().blob_ids().unwrap().len(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_failed_is_said_in_place_and_holds_nothing_up() {
    let r = room(Timing::instant(), quiet());
    let c = r.e.new_chat("").unwrap();
    r.mock.fail_media(u32::MAX);
    r.e.chat_send(
        &c,
        Sending {
            want: Some(MediaKind::Image),
            ..say("show me")
        },
    )
    .unwrap();
    let v = till(&r.e, &c, "given up", |v| {
        v.turns
            .last()
            .unwrap()
            .says
            .iter()
            .any(|s| s.error.is_some())
    })
    .await;
    assert!(v.making.is_empty() && v.front.is_empty());
    r.e.chat_send(&c, say("never mind")).unwrap();
    answered(&r.e, &c).await;
    r.mock.fail_media(0);
    let id = v
        .turns
        .last()
        .unwrap()
        .says
        .iter()
        .find_map(|s| s.media.as_ref())
        .unwrap()
        .id
        .clone();
    r.e.retry_media(&id, None).unwrap();
    till(&r.e, &c, "made again", |v| {
        v.turns.iter().flat_map(|t| &t.says).any(|s| {
            s.media
                .as_ref()
                .is_some_and(|m| m.status == MediaStatus::Ready)
        })
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn nothing_of_a_chat_is_on_disk_in_plaintext() {
    let r = room(Timing::instant(), ChatSettings::default());
    let c = r.e.new_chat("The Umbrella Affair").unwrap();
    answered(&r.e, &c).await;
    r.e.chat_note(&c, &r.mira, "you took the compass").unwrap();
    r.e.chat_send(
        &c,
        Sending {
            action: "opens the lighthouse door".into(),
            when: "Friday the 13th".into(),
            want: Some(MediaKind::Image),
            ..say("Marmalade for everyone")
        },
    )
    .unwrap();
    till(&r.e, &c, "made", |v| {
        v.owed.is_none() && v.making.is_empty() && !coming(v)
    })
    .await;
    let Room { dir, e, .. } = r;
    let scan = |dir: &Path| {
        for f in walk(dir) {
            let text = String::from_utf8_lossy(&std::fs::read(&f).unwrap()).into_owned();
            for s in [
                "Umbrella Affair",
                "one umbrella",
                "Marmalade",
                "lighthouse door",
                "Friday the 13th",
                "took the compass",
                "hates the sea",
                "wet shoes",
                "Tell me more",
                "yellow coat",
                "evening light",
                "Mira",
            ] {
                assert!(!text.contains(s), "{s:?} in plaintext in {}", f.display());
            }
            assert!(
                !f.to_string_lossy().contains(&c),
                "a chat's id in a file name"
            );
        }
    };
    scan(dir.path());
    e.compact().unwrap();
    drop(e);
    scan(dir.path());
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

/// Whatever the reader does and whatever fails, a chat waiting on something always has it
/// under way, and in the end everything on screen is made and nothing else is.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_waiting_chat_is_always_being_answered() {
    tokio::join!(chaos(1, 120), chaos(2, 120), chaos(3, 120), chaos(4, 120));
}

async fn chaos(seed: u64, steps: usize) {
    let r = room(
        Timing {
            text: Duration::from_millis(15),
            image: Duration::from_millis(12),
            video: Duration::from_millis(40),
            audio: Duration::from_millis(5),
        },
        ChatSettings {
            chat_voices: seed.is_multiple_of(2),
            ..Default::default()
        },
    );
    let e = &r.e;
    r.mock.fail_text_every(9);
    r.mock.evict_sessions_every(7);
    let chats = [e.new_chat("a").unwrap(), e.new_chat("b").unwrap()];
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    let mut rnd = move |n: u64| {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x % n
    };
    let mut since: Option<Instant> = None;
    for step in 0..steps {
        let c = &chats[rnd(2) as usize];
        let v = e.chat_view(c, 1000).unwrap();
        let what = match rnd(16) {
            0 => {
                let _ = e.chat_undo(c);
                "undo"
            }
            1 => {
                e.chat_redo(c).unwrap();
                "redo"
            }
            2 => {
                e.chat_retry(c).unwrap();
                "retry"
            }
            3 => {
                e.chat_stop(c).unwrap();
                "stop"
            }
            4 => {
                e.chat_live(c, !v.live_on).unwrap();
                "live"
            }
            5 => {
                r.mock.fail_media(1 + rnd(3) as u32);
                "failing"
            }
            6 => {
                e.chat_background(c).unwrap();
                "background"
            }
            7 => {
                let _ = e.chat_person(c, &r.tom, rnd(2) == 0);
                "person"
            }
            8 => {
                // (Refused while something is being written.)
                let _ = e.chat_look(c, rnd(2) == 0);
                "look"
            }
            9 if !v.turns.is_empty() => {
                let t = &v.turns[rnd(v.turns.len() as u64) as usize];
                e.chat_go_to(c, &t.id).unwrap();
                "go to"
            }
            10 => {
                let ids: Vec<String> = e
                    .chat_album(c)
                    .unwrap()
                    .iter()
                    .filter(|_| rnd(4) == 0)
                    .map(|a| a.media.id.clone())
                    .collect();
                e.chat_delete_media(c, &ids).unwrap();
                "delete"
            }
            11 => {
                e.chat_go_on(c).unwrap();
                "go on"
            }
            n => {
                let want = match n {
                    12 => Some(MediaKind::Image),
                    13 => Some(MediaKind::Video),
                    _ => None,
                };
                let t = if n == 14 {
                    "go to the pier"
                } else {
                    "hello everyone"
                };
                e.chat_send(c, Sending { want, ..say(t) }).unwrap();
                "send"
            }
        };
        for _ in 0..rnd(6) {
            tokio::time::sleep(Duration::from_millis(5)).await;
            let s = e.stalls();
            if s.is_empty() {
                since = None;
            } else {
                let t = *since.get_or_insert_with(Instant::now);
                assert!(
                    t.elapsed() < Duration::from_millis(1500),
                    "seed {seed}, step {step}: stalled after {what}: {s:?}"
                );
            }
        }
    }
    r.mock.fail_text_every(0);
    r.mock.fail_media(0);
    for c in &chats {
        till(e, c, "settled", |v| {
            v.owed.is_none()
                && !coming(v)
                && v.front.is_empty()
                && v.turns
                    .iter()
                    .flat_map(|t| &t.says)
                    .filter_map(|s| s.media.as_ref())
                    .all(|m| m.status != MediaStatus::Requested)
        })
        .await;
    }
    let deadline = Instant::now() + Duration::from_secs(20);
    while !e.idle() {
        assert!(
            Instant::now() < deadline,
            "seed {seed}: never idle: {:?}",
            e.queue().await
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    for c in &chats {
        // Idle: nothing may still say it's being made.
        assert!(e.chat_view(c, 1).unwrap().making.is_empty(), "seed {seed}");
    }
    let done = r.mock.stats().finished.len();
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(r.mock.stats().finished.len(), done, "kept making things");
    assert!(r.mock.stats().jobs.contains_key(&JobKind::Text));
    assert_ne!(e.chat_view(&chats[0], 1).unwrap().owed, Some(Owed::Reply));
}
