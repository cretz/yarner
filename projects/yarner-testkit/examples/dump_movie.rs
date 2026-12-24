//! Print a movie's clips from its encrypted store (no generation): for reviewing what the
//! storyteller wrote, clip by clip.
//!
//! `cargo run -p yarner-testkit --example dump_movie -- <data-dir> <passphrase>`
//!
//! Each clip: where it starts, cut or continue, its length, cast and speakers, what
//! happens, the prompt as written and (when it differs) as sent to the video model. The
//! film's plan is printed where it starts (`PLAN=0`: not). `MEDIA=<id> OUT=<file>` writes
//! one clip, decrypted, to `<file>`. `CHAT=1`: each clip's turn as given to the
//! storyteller, and its reply.

use yarner_engine::model::{Graph, Join, Record, Show};
use yarner_engine::movie;
use yarner_format::{Install, KdfParams};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let inst =
        Install::open_with(std::path::Path::new(&args[1]), KdfParams::insecure_fast()).unwrap();
    let show_plan = std::env::var("PLAN").map_or(true, |v| v != "0");
    for story in inst.unlock(&args[2]).unwrap() {
        let mut g = Graph::default();
        for r in story.open_graph().unwrap().1 {
            if let Ok(rec) = serde_json::from_slice::<Record>(&r) {
                g.apply(rec);
            }
        }
        if let (Some(id), Some(out)) = (std::env::var_os("MEDIA"), std::env::var_os("OUT")) {
            let id = id.to_string_lossy().to_string();
            let m = &g.media[&id];
            let bytes = story.read_blob(m.blob.as_ref().expect("not made")).unwrap();
            std::fs::write(&out, &bytes[..]).unwrap();
            println!("wrote {id} ({:?}) to {}", m.mime, out.to_string_lossy());
            return;
        }
        let view = movie::film_view(&g, &[]);
        let (mut cuts, mut conts, mut words) = (0, 0, 0usize);
        println!(
            "clips {} | made {:.0}s of ~{:.0}s planned | ended {}",
            view.clips.len(),
            view.made_secs,
            view.planned_secs,
            view.ended
        );
        for (i, c) in view.clips.iter().enumerate() {
            let b = &g.beats[&c.beat];
            let clip = b.clip.clone().unwrap_or_default();
            let m = match &b.show {
                Show::New { media } => g.media.get(media),
                _ => None,
            };
            match c.join {
                Join::Cut => cuts += 1,
                Join::Continue => conts += 1,
            }
            if let Some(p) = clip.plan.as_ref().filter(|_| show_plan) {
                println!("\n# SCRIPT\n{}", p.script);
                println!("\n# PLAN (from clip {})\n{}", i + 1, movie::plan_text(p, i));
            }
            if let Some(l) = &c.label {
                println!("\n## SCENE {l}");
            }
            println!(
                "\n### Clip {} at {:.0}s [{}, {:.1}s, {:?}] cast: {} | speaking: {}",
                i + 1,
                c.start,
                if c.join == Join::Cut {
                    "cut"
                } else {
                    "continue"
                },
                c.seconds,
                c.status,
                m.map(|m| m.objects.join(", ")).unwrap_or_default(),
                clip.speaking.join(", ")
            );
            println!("WHAT: {}", c.what);
            if let Some(m) = m {
                words += m.prompt.split_whitespace().count();
                println!("PROMPT: {}", m.prompt);
                match &m.made.sent {
                    Some(s) => println!(
                        "SENT ({}, {} refs, {} voices{}): {}",
                        s.model,
                        s.refs.len(),
                        s.voices,
                        if s.after_take.is_some() {
                            ", the first picture is the clip before's last frame"
                        } else {
                            ""
                        },
                        if s.prompt == m.prompt {
                            "the prompt above, word for word".to_string()
                        } else {
                            s.prompt.clone()
                        }
                    ),
                    None => println!("SENT: not yet"),
                }
            }
            // `CHAT=1`: the turn the storyteller was given for this clip, and its reply.
            if std::env::var("CHAT").is_ok_and(|v| v == "1") {
                println!("TURN:\n{}", b.turn.as_deref().unwrap_or("(none)"));
                println!("REPLY:\n{}", b.reply.as_deref().unwrap_or("(none)"));
            }
        }
        let n = view.clips.len().max(1);
        println!(
            "\ncuts {cuts}, continues {conts}, prompt words/clip {}",
            words / n
        );
    }
}
