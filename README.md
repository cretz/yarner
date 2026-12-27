# yarner

Make interactive stories, movies, radio stations and chats with AI models on your own GPU.

Generation runs on [thinfer](https://github.com/cretz/thinfer), and everything yarner
stores is encrypted.

Early days: expect rough edges.

## The four kinds

### Story

Read it screen by screen, with pictures or video, and choose what happens.

1. In Setup, describe the story, its look, and its characters and places.
2. **Play & edit** to build it: re-roll a screen, change a prompt, go back, or try other
   choices.
3. **Start** to play it from the beginning, with save slots.

### Movie

A film with a script, a cast and spoken lines, made clip by clip.

1. In Setup, say what happens, how it looks, who is in it and how long it runs.
2. **Watch the movie**: clips are made just ahead of you.
3. **Watch & edit** to make clips again. **Download** saves it as one mp4 (not encrypted).

### Radio

A station that plays songs made for it (experimental).

1. In Setup, describe the vibe. Add a recording to copy the sound of, if you like.
2. **Listen**: rate songs, request new ones, and replay any from the library.

### Chat

Chat with people you make up, one or a group, by text or as if you were there (experimental).

1. In Setup, describe the situation, who you are, and who you chat with.
2. **Start a chat**: as many as you like from one setup, each kept.
3. Ask for pictures and videos as you go. **Photo chat** keeps a live picture of them above
   the messages.

## Run it

You need [Rust](https://rustup.rs/), [Node](https://nodejs.org/) 24 with pnpm, and a
`thinfer-serve` binary built from thinfer.

    rustup target add wasm32-unknown-unknown
    cargo install wasm-bindgen-cli --version 0.2.126

    cd projects/yarner-client
    pnpm install && pnpm build:wasm && pnpm build
    cd ..
    cargo run --release -p yarner-server -- --client yarner-client/dist --thinfer-managed --thinfer-bin path/to/thinfer-serve --thinfer-download

Open <http://127.0.0.1:7878>, choose **New**, and pick a kind and a passphrase.

No GPU? Replace the `--thinfer-*` options with `--mock` to try it with placeholder content.

## Options

`--help` lists them all. The main ones:

| Option | What it does |
| --- | --- |
| `--data <dir>` | Where everything is kept (default `yarner-data`) |
| `--config <file>` | Read options from a TOML file, e.g. `thinfer-managed = true` |
| `--thinfer-managed` | Run a private thinfer-serve, stopped when yarner exits |
| `--thinfer-download` | Let it download missing models |
| `--thinfer-text-ram <size>` | RAM for the text model (default `6G`; `16G` is about twice as fast) |
| `--thinfer-session-ram <size>` | RAM for remembering text already read (default `4G`) |
| `--thinfer-vault-dir <dir>` | Use the LoRA adapters in your thinfer vault |
| `--thinfer <url>` | Use a thinfer-serve you run yourself, with `--thinfer-token` |
| `--bind <addr> --self-signed` | Open it to your network over HTTPS, e.g. to use a phone |

## Sharing

**Export** a story or movie to a file with its own passphrase. Open it with **Open a
file**, in yarner or in a copy of `yarner-client/dist` on any static web host. That needs
no GPU, but choices nobody has written yet are closed.

## Encryption

Stories, prompts, media and saves are encrypted on disk with your passphrase. **If you
forget it, they are gone.** Keys stay in memory only while something is open.

## Development

See [yarner-client](projects/yarner-client/README.md) for the web client. The rest is Rust:
`cargo test` in `projects`.

## Contributing

yarner is developed by AI, and the code quality reflects that.

- **Issues** are welcome: bugs, ideas and questions.
- **Pull requests** are not accepted.
