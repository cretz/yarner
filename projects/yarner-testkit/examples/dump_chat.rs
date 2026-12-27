//! Prints every chat of a scenario as the model wrote it: `dump_chat <data> <passphrase>`.

use yarner_engine::model::Graph;
use yarner_format::Install;

fn main() {
    let mut a = std::env::args().skip(1);
    let (dir, pass) = (a.next().expect("data dir"), a.next().expect("passphrase"));
    let inst = Install::open(dir.as_ref()).expect("data dir");
    for story in inst.unlock(&pass).expect("unlock") {
        let (_, records) = story.open_graph().expect("graph");
        let mut g = Graph::default();
        for r in &records {
            g.apply(serde_json::from_slice(r).expect("record"));
        }
        for s in g.chats.states.values() {
            println!("===== {}", s.name);
            println!(
                "{}\n",
                yarner_engine::chat::system(&g.chats.starts[&s.id].scenario, s.live)
            );
            for t in g.chats.on(&s.id) {
                if let Some(x) = &t.sent {
                    println!(">>> *{}* {}\n", x.action, x.text);
                } else if let Some(e) = &t.event {
                    println!(">>> {e:?}\n");
                } else {
                    println!("{}{}\n", t.raw, if t.cut { " <CUT>" } else { "" });
                }
                if let Some(m) = g.chats.memories.get(&t.id) {
                    println!("--- remembered:\n{}\n", m.text);
                }
            }
        }
    }
}
