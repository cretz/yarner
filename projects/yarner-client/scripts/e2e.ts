// End-to-end test: starts the real server (mock generator, instant) on a temp data dir and a
// free port, serves the built client, and drives a full session in headless Chromium.
//
//   pnpm test:e2e                 (builds the client first)
//   YARNER_BIN=path/to/yarner     (default: ../target/debug/yarner[.exe])
//   SHOTS=dir                     (save screenshots there)

import assert from "node:assert/strict";
import { spawn, type ChildProcess } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { createServer as createHttpServer } from "node:http";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { crc32, deflateSync } from "node:zlib";
import { chromium, type Page } from "playwright";

const here = dirname(fileURLToPath(import.meta.url));
const client = resolve(here, "..");
const exe = process.platform === "win32" ? "yarner.exe" : "yarner";
const bin = process.env.YARNER_BIN ?? resolve(client, "..", "target", "debug", exe);
const shots = process.env.SHOTS;
/** Script errors on the page so far (shown when a step fails). */
const pageErrors: string[] = [];
const PASS = "e2e passphrase";
const TITLE = "The Lighthouse";

/** An entry of the menu (its button is on every screen and place). */
async function fromMenu(page: Page, entry: string) {
  // (A place open over a screen has its own button: the last one is on top.)
  await page.locator("button[name=menu]").last().click();
  await page.click(`.menu-sheet .menu-item:text-is("${entry}")`);
}

async function toHome(page: Page) {
  await page.locator("button[name=menu]").last().click();
  await page.click('.menu-sheet .menu-item[name="home"]');
  await page.waitForSelector(".home-card .story-title");
  await page.waitForSelector(".menu-sheet", { state: "detached" });
}

/** A small solid-color PNG for the uploaded reference picture. */
function png(w: number, h: number, rgb: [number, number, number]): Buffer {
  const chunk = (type: string, body: Buffer) => {
    const len = Buffer.alloc(4);
    len.writeUInt32BE(body.length);
    const crc = Buffer.alloc(4);
    crc.writeUInt32BE(crc32(Buffer.concat([Buffer.from(type), body])));
    return Buffer.concat([len, Buffer.from(type), body, crc]);
  };
  const head = Buffer.alloc(13);
  head.writeUInt32BE(w, 0);
  head.writeUInt32BE(h, 4);
  head.set([8, 2, 0, 0, 0], 8);
  const row = Buffer.concat([
    Buffer.from([0]),
    Buffer.from(Array.from({ length: w }, () => rgb).flat()),
  ]);
  const raw = Buffer.concat(Array.from({ length: h }, () => row));
  return Buffer.concat([
    Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]),
    chunk("IHDR", head),
    chunk("IDAT", deflateSync(raw)),
    chunk("IEND", Buffer.alloc(0)),
  ]);
}
const PNG = png(64, 48, [180, 120, 60]);

function freePort(): Promise<number> {
  return new Promise((ok, fail) => {
    const s = createServer();
    s.once("error", fail);
    s.listen(0, "127.0.0.1", () => {
      const port = (s.address() as { port: number }).port;
      s.close(() => ok(port));
    });
  });
}

async function waitForServer(url: string, proc: ChildProcess) {
  for (let i = 0; i < 200; i++) {
    if (proc.exitCode !== null) throw new Error(`server exited with ${proc.exitCode}`);
    try {
      if ((await fetch(url)).ok) return;
    } catch {
      // Not up yet.
    }
    await new Promise((r) => setTimeout(r, 100));
  }
  throw new Error("server didn't start");
}

let step = 0;
/** A wait that says which one timed out. */
async function at<T>(what: string, f: () => Promise<T>): Promise<T> {
  try {
    return await f();
  } catch (e) {
    throw new Error(`${what}: ${(e as Error).message.split("\n")[0]}`);
  }
}

async function check(name: string, page: Page, f: () => Promise<void>) {
  step++;
  process.stdout.write(`${String(step).padStart(2)}. ${name} ... `);
  try {
    await f();
  } catch (e) {
    if (shots) await page.screenshot({ path: join(shots, "FAILED.png") });
    if (process.env.E2E_DEBUG)
      console.log(
        await page.evaluate(() => document.querySelector(".play")?.outerHTML.slice(0, 3000)),
      );
    console.log(
      await page
        .locator("#toasts")
        .textContent()
        .catch(() => ""),
    );
    if (pageErrors.length) console.log(`page errors:\n${pageErrors.slice(-5).join("\n")}`);
    throw e;
  }
  if (shots)
    await page.screenshot({
      path: join(shots, `${String(step).padStart(2, "0")}-${name.replace(/\W+/g, "-")}.png`),
    });
  console.log("ok");
}

/** Serve the built client as plain static files: the player with no yarner server. */
async function staticHost(): Promise<{ url: string; close: () => void }> {
  const types: Record<string, string> = {
    html: "text/html",
    js: "text/javascript",
    css: "text/css",
    wasm: "application/wasm",
  };
  const dist = join(client, "dist");
  const srv = createHttpServer((req, res) => {
    const path = decodeURIComponent((req.url ?? "/").split("?")[0]);
    const file = join(dist, path === "/" ? "index.html" : path);
    if (!file.startsWith(dist) || !existsSync(file) || (path.endsWith("/") && path !== "/")) {
      res.writeHead(404, { "content-type": "text/html" }).end("<h1>not found</h1>");
      return;
    }
    const ext = file.split(".").pop() ?? "";
    res.writeHead(200, {
      "content-type": types[ext] ?? "application/octet-stream",
    });
    res.end(readFileSync(file));
  });
  const port = await freePort();
  await new Promise<void>((ok) => srv.listen(port, "127.0.0.1", ok));
  return { url: `http://127.0.0.1:${port}/`, close: () => srv.close() };
}

const attr = async (page: Page, name: string) => (await page.getAttribute(".play", name)) ?? "";
const depth = async (page: Page) => Number(await attr(page, "data-depth"));

/** Click through lines until the beat changes (or choices appear). */
async function nextBeat(page: Page) {
  // Tap on until the screen changes, by what the page shows rather than by fixed waits:
  // a busy machine can take seconds for the next screen (a tap that only finishes the
  // typing changes nothing to wait for, so each wait is short and the budget is overall).
  const before = await attr(page, "data-beat");
  const deadline = Date.now() + 60_000;
  while (Date.now() < deadline) {
    if (await page.locator(".choices").isVisible()) return "choices";
    if (await page.locator(".endcard").isVisible()) return "end";
    const line = await attr(page, "data-line");
    await page.locator(".dialog").click();
    await page
      .waitForFunction(
        ([b, l]) => {
          const p = document.querySelector(".play");
          const shown = (s: string) =>
            (document.querySelector(s) as HTMLElement | null)?.offsetParent != null;
          return (
            p?.getAttribute("data-beat") !== b ||
            p?.getAttribute("data-line") !== l ||
            shown(".choices") ||
            shown(".endcard")
          );
        },
        [before, line],
        { timeout: 1000 },
      )
      .catch(() => {});
    if ((await attr(page, "data-beat")) !== before) return "moved";
  }
  throw new Error("the story didn't move on");
}

async function main() {
  if (!existsSync(bin)) throw new Error(`no server binary at ${bin}: cargo build -p yarner-server`);
  if (!existsSync(join(client, "dist", "index.html"))) throw new Error("build the client first");
  if (shots) mkdirSync(shots, { recursive: true });
  const data = mkdtempSync(join(tmpdir(), "yarner-e2e-"));
  const port = await freePort();
  const base = `http://127.0.0.1:${port}`;
  const server = spawn(
    bin,
    [
      "--mock",
      "--mock-scale",
      "0",
      "--data",
      data,
      "--client",
      join(client, "dist"),
      "--bind",
      `127.0.0.1:${port}`,
      "--diag",
      join(data, "diag.log"),
    ],
    { stdio: ["ignore", "ignore", "pipe"] },
  );
  let log = "";
  server.stderr?.on("data", (d: Buffer) => (log += d.toString()));
  const browser = await chromium.launch({ headless: true });
  try {
    await waitForServer(base, server);
    const ctx = await browser.newContext({
      viewport: { width: 1280, height: 720 },
      acceptDownloads: true,
    });
    // Every clip the page starts playing (voices, sounds), by URL.
    await ctx.addInitScript(() => {
      const played: string[] = [];
      (globalThis as { __yarnerPlayed?: string[] }).__yarnerPlayed = played;
      const play = HTMLMediaElement.prototype.play;
      HTMLMediaElement.prototype.play = function (this: HTMLMediaElement) {
        if (this instanceof HTMLAudioElement) played.push(this.src);
        return play.call(this);
      };
    });
    const page = await ctx.newPage();
    if (process.env.E2E_DEBUG)
      page.on("response", async (r) => {
        if (/\/plays\/[^/]+(\/advance)?$/.test(r.url()))
          console.log(
            `[api] ${r.url().replace(/.*\/plays/, "plays")} ${(await r.text().catch(() => "")).slice(0, 4000)}`,
          );
      });
    const errors: string[] = [];
    page.on("pageerror", (e) => (errors.push(e.message), pageErrors.push(e.message)));
    await page.goto(base);

    await check("the LoRA vault: set, kept by the server only, forgotten", page, async () => {
      // A password the vault refuses isn't taken.
      await page.click(".vault-open");
      await page.fill("input[name=vault-password]", "wrong pass");
      await page.click('.modal button:has-text("Use it")');
      await page.waitForSelector('.toast:has-text("doesn\'t open the vault")');
      await page.keyboard.press("Escape");
      await page.waitForSelector('.vault-open:has-text("LoRA vault…")');
      await page.click(".vault-open");
      await page.fill("input[name=vault-password]", "vault pass");
      await page.click('.modal button:has-text("Use it")');
      await page.waitForSelector('.vault-open:has-text("LoRA vault: on")');
      // The server holds it (memory only); the page keeps nothing.
      await page.reload();
      await page.waitForSelector('.vault-open:has-text("LoRA vault: on")');
      const stored = await page.evaluate(() =>
        JSON.stringify({ ...localStorage, ...sessionStorage }),
      );
      assert.ok(!stored.includes("vault pass"), stored);
      await page.click(".vault-open");
      await page.click('.modal button:has-text("Forget it")');
      await page.waitForSelector('.vault-open:has-text("LoRA vault…")');
    });

    await check("create story", page, async () => {
      await page.click('[data-tab="new"]');
      // A story is what's made unless a movie is picked.
      await page.waitForSelector('.kind-option.on[name="kind-story"]');
      await page.fill("input[name=title]", TITLE);
      await page.fill("input[name=new-passphrase]", PASS);
      await page.fill("input[name=confirm]", PASS);
      await page.click('button:has-text("Create story")');
      await page.waitForSelector(".setup");
      // A story's setup: nothing of a movie's, and no switching what it is.
      await page.waitForSelector("input[name=picture_gap]");
      assert.equal(await page.locator("select[name=kind]").count(), 0);
      assert.equal(await page.locator("input[name=min_minutes]").count(), 0);
      assert.equal(await page.locator("input[name=one_take]").count(), 0);
    });

    await check("setup prompts", page, async () => {
      await page.fill(
        "textarea[name=prompt-story]",
        "A lighthouse keeper finds a door in the rock.",
      );
      await page.locator("textarea[name=prompt-style]").focus();
      await page.waitForSelector(
        '.prompt-field:has(textarea[name=prompt-story]) .save-state:has-text("Saved")',
      );
      await page.fill("textarea[name=prompt-style]", "Painterly, moody, film grain");
      await page.locator("input[name=story-title]").focus();
      await page.waitForSelector(
        '.prompt-field:has(textarea[name=prompt-style]) .save-state:has-text("Saved")',
      );
    });

    await check("extra direction: add one, remove it, it stays gone", page, async () => {
      const dir = page.locator('.prompt-field:has(textarea[name^="prompt-d"])');
      await page.click('button:has-text("+ Add direction")');
      await dir.locator("textarea").fill("Keep chapters short.");
      await page.locator("input[name=story-title]").focus();
      await dir.locator('.save-state:has-text("Saved")').waitFor();
      await dir.locator('button:has-text("Remove")').click();
      await dir.waitFor({ state: "detached" });
      await page.reload();
      await page.waitForSelector("textarea[name=prompt-story]");
      assert.equal(await dir.count(), 0);
    });

    await check("LoRA adapters picked per model in Settings, kept", page, async () => {
      const picker = page.locator(".loras");
      await picker.locator("text=Open the LoRA vault").waitFor();
      // Opened (as from the stories screen): the vault's adapters for each model show.
      await page.evaluate(() =>
        fetch("/api/vault", {
          method: "POST",
          headers: { "content-type": "application/json" },
          body: JSON.stringify({ password: "vault pass" }),
        }),
      );
      await page.reload();
      const first = page.locator(".lora-model").first();
      await first.locator('.lora:has-text("Ink wash") input[name=lora-on]').check();
      await first.locator('.lora:has-text("Ink wash") input[name=lora-weight]').fill("0.6");
      await first.locator('.lora:has-text("Ink wash") input[name=lora-weight]').blur();
      await page.click('button:has-text("Save settings")');
      await page.waitForSelector('.toast:has-text("Settings saved")');
      await page.reload();
      const again = page.locator(".lora-model").first();
      await again.locator('.lora:has-text("Ink wash") input[name=lora-on]:checked').waitFor();
      assert.equal(
        await again.locator('.lora:has-text("Ink wash") input[name=lora-weight]').inputValue(),
        "0.6",
      );
      assert.ok(
        !(await again.locator('.lora:has-text("Film grain") input[name=lora-on]').isChecked()),
      );
      await page.evaluate(() =>
        fetch("/api/vault", {
          method: "POST",
          headers: { "content-type": "application/json" },
          body: JSON.stringify({ password: null }),
        }),
      );
    });

    await check("paused: Setup says so and resumes, before any story is played", page, async () => {
      await page.evaluate(() =>
        fetch("/api/gpu", {
          method: "POST",
          headers: { "content-type": "application/json" },
          body: JSON.stringify({ paused: true }),
        }),
      );
      await page.reload();
      const banner = page.locator(".paused-banner");
      await at("the paused note on Setup", () => banner.locator("text=Paused").waitFor());
      await banner.locator("button[name=gpu-toggle]").click();
      await at("the note gone once resumed", () =>
        banner.locator("text=Paused").waitFor({ state: "detached" }),
      );
      assert.equal(
        await page.evaluate(() =>
          fetch("/api/gpu")
            .then((r) => r.json())
            .then((j) => j.state),
        ),
        "running",
      );
    });

    await check("object with uploaded and painted pictures", page, async () => {
      await page.fill("input[name=new-object-name]", "Mara");
      await page.fill("textarea[name=new-object-description]", "The keeper. Tired, stubborn.");
      await page.click(".new-object button[type=submit]");
      const card = page.locator(".object-card", { hasText: "" }).first();
      await card.waitFor();
      await card.locator("input[name=ref-upload]").setInputFiles({
        name: "mara.png",
        mimeType: "image/png",
        buffer: PNG,
      });
      await card.locator(".ref img").first().waitFor();
      await card.locator("textarea[name=gen-prompt]").fill("portrait in oils");
      await card.locator('button:has-text("Paint")').click();
      await page.waitForFunction(
        () => document.querySelectorAll(".object-card .ref img").length === 2,
      );
      const loaded = await card
        .locator(".ref img")
        .first()
        .evaluate((i: HTMLImageElement) => i.complete && i.naturalWidth > 0);
      assert.ok(loaded, "uploaded reference picture should load");
      // A picture's "use for" is an edit like any other: Save lights up and keeps it.
      const save = card.locator('button:has-text("Save changes")');
      assert.ok(await save.isDisabled());
      await card.locator("textarea[name=ref-use]").first().fill("face only");
      await page.waitForFunction(
        () => !document.querySelector<HTMLButtonElement>(".object-card button.primary")?.disabled,
      );
      await save.click();
      await page.waitForFunction(
        () => document.querySelector<HTMLButtonElement>(".object-card button.primary")?.disabled,
      );
      await page.reload();
      await page.waitForFunction(() =>
        [...document.querySelectorAll<HTMLTextAreaElement>("textarea[name=ref-use]")].some(
          (t) => t.value === "face only",
        ),
      );
    });

    await check(
      "a talking object: its voice made in setup, a clip per delivery",
      page,
      async () => {
        const card = page.locator(".object-card").first();
        await card.locator("input[name=object-talks]").check();
        await card.locator(".voice").waitFor();
        assert.equal(await card.locator(".delivery").count(), 6, "the default deliveries");
        assert.ok(
          await card.locator("button[name=voice-make]").isDisabled(),
          "needs a description",
        );
        await card
          .locator("textarea[name=voice-description]")
          .fill("a low, tired woman's voice, slow and dry");
        await card.locator("button[name=voice-make]").click();
        await page.waitForFunction(
          () => document.querySelectorAll(".object-card .delivery audio.clip").length === 6,
        );
        // Made and saved together: nothing left to save, and it's there after a reload.
        await page.waitForFunction(
          () => document.querySelector<HTMLButtonElement>(".object-card button.primary")?.disabled,
        );
        // One made again alone: a new take of that one.
        const firstClip = await card.locator(".delivery audio.clip").first().getAttribute("src");
        await card.locator(".delivery").first().locator("button[name=delivery-make]").click();
        await page.waitForFunction(
          (old) => {
            const a = document.querySelector<HTMLAudioElement>(".object-card .delivery audio.clip");
            return !!a && !a.src.endsWith(old ?? "-");
          },
          firstClip?.split("/").pop() ?? "",
        );
        // A delivery of the author's own.
        await card.locator("button[name=delivery-add]").click();
        await card.locator(".delivery").nth(6).locator("input[name=delivery-name]").fill("wry");
        await card
          .locator(".delivery")
          .nth(6)
          .locator("input[name=delivery-how]")
          .fill("dry and amused, half a smile");
        await card.locator('button:has-text("Save changes")').click();
        await page.reload();
        await page.waitForFunction(
          () => document.querySelectorAll(".object-card .delivery").length === 7,
        );
        assert.ok(await page.locator("input[name=object-talks]").first().isChecked());
        assert.equal(await page.locator(".object-card .delivery audio.clip").count(), 6);
        // The clip is real audio, served from the story.
        const src = await page
          .locator(".object-card .delivery audio.clip")
          .first()
          .getAttribute("src");
        const r = await page.evaluate(async (u) => {
          const res = await fetch(u!);
          return {
            type: res.headers.get("content-type"),
            head: [...new Uint8Array(await res.arrayBuffer()).slice(0, 4)],
          };
        }, src);
        assert.equal(r.type, "audio/wav");
        assert.deepEqual(r.head, [82, 73, 70, 70], "RIFF");
        // Settings: the generator's voice and sound models, and who reads the narration.
        await page.waitForFunction(() =>
          [...document.querySelectorAll<HTMLOptionElement>("select[name=voice_model] option")].some(
            (o) => o.value === "qwen3-tts",
          ),
        );
        const narrators = await page.locator("select[name=narrator] option").allTextContents();
        assert.ok(narrators.includes("Mara"), narrators.join("|"));
        assert.ok(await page.locator("input[name=voices]").isChecked());
      },
    );

    await check("nothing is written before Start, wherever you go", page, async () => {
      const made = () =>
        page.evaluate(async () => {
          const h = sessionStorage.getItem("yarner.handle");
          return (await (await fetch(`/api/s/${h}`)).json()) as {
            started: boolean;
            plays: unknown[];
          };
        });
      await fromMenu(page, "Being made");
      await page.waitForSelector(".queue-panel");
      await page.keyboard.press("Escape");
      await page.waitForSelector(".modal-back", { state: "detached" });
      await fromMenu(page, "Preferences");
      await page.waitForSelector('.cover h2:has-text("Preferences")');
      await page.keyboard.press("Escape");
      await page.waitForSelector(".modal-back", { state: "detached" });
      await toHome(page);
      await page.click("button[name=menu]");
      await page.waitForSelector(".menu-sheet .menu-item");
      // The same list as ever: what needs a story under way waits for it.
      for (const x of ["Back to the story", "Edit", "Map", "Steer"])
        await page.waitForSelector(`.menu-sheet .menu-item:text-is("${x}")[disabled]`);
      await page.keyboard.press("Escape");
      await fromMenu(page, "Setup");
      await page.waitForSelector("button[name=start]");
      await page.waitForTimeout(500);
      const i = await made();
      assert.equal(i.started, false);
      assert.equal(i.plays.length, 0);
    });

    await check("start playing", page, async () => {
      await page.click("button[name=start]");
      await page.waitForSelector(".play");
      await page.waitForFunction(() => document.querySelector(".play")?.getAttribute("data-beat"));
      await page.waitForSelector(".scene img.layer.on");
      assert.equal(await depth(page), 1);
    });

    let chose = "";
    await check("advance through beats and a choice", page, async () => {
      // Two screens past the choice at least: the "back" step after takes one back, and
      // history must still show the choice (it once ended on the choice's own screen).
      let past = 0;
      for (let i = 0; i < 40 && (!chose || (await depth(page)) < Math.max(4, past + 2)); i++) {
        if ((await nextBeat(page)) !== "choices") continue;
        const c = page.locator(".choice").nth(chose ? 0 : 1);
        if (!chose) {
          chose = (await c.locator(".label").textContent()) ?? "";
          await c.hover();
          await page.waitForTimeout(700);
        }
        const before = await attr(page, "data-beat");
        const first = !past;
        await c.click();
        await page.waitForFunction(
          (b) => document.querySelector(".play")?.getAttribute("data-beat") !== b,
          before,
        );
        if (first) past = await depth(page);
      }
      assert.ok(chose, "expected a choice");
      assert.ok((await depth(page)) >= past + 2, "read on past the choice");
      assert.ok((await depth(page)) >= 3, "should be a few beats in");
    });

    await check("her lines are spoken as they show", page, async () => {
      // Read on until a screen where she speaks (the mock picks speakers at random).
      for (let i = 0; i < 30; i++) {
        const played = await page.evaluate(
          () => (globalThis as { __yarnerPlayed?: string[] }).__yarnerPlayed ?? [],
        );
        if (played.some((u) => u.includes("/media/"))) break;
        if ((await nextBeat(page)) === "choices") {
          const before = await attr(page, "data-beat");
          await page.locator(".choice").first().click();
          await page.waitForFunction(
            (b) => document.querySelector(".play")?.getAttribute("data-beat") !== b,
            before,
          );
        }
      }
      const played = await page.evaluate(
        () => (globalThis as { __yarnerPlayed?: string[] }).__yarnerPlayed ?? [],
      );
      const clips = played.filter((u) => u.includes("/media/"));
      assert.ok(clips.length > 0, "no voice or sound was played");
      const types = await page.evaluate(
        async (us) =>
          Promise.all(us.map(async (u) => (await fetch(u)).headers.get("content-type"))),
        clips.slice(0, 5),
      );
      assert.ok(
        types.every((t) => t === "audio/wav"),
        types.join("|"),
      );
    });

    await check("back", page, async () => {
      // Back steps back through the screen's lines, then to the screen before: each
      // press waits for its own effect (a fixed wait raced a slow load into two backs).
      const d = await depth(page);
      for (let i = 0; i < 10 && (await depth(page)) === d; i++) {
        const line = Number(await attr(page, "data-line"));
        await page.click('.quick button:has-text("Back")');
        await page.waitForFunction(
          ([d, line]) => {
            const p = document.querySelector(".play");
            // On its first line, back goes to the screen before: wait for that.
            if (Number(p?.getAttribute("data-depth")) !== d) return true;
            return line > 0 && Number(p?.getAttribute("data-line")) !== line;
          },
          [d, line],
        );
      }
      assert.equal(await depth(page), d - 1);
      await nextBeat(page);
    });

    let savedBeat = "";
    await check("save", page, async () => {
      savedBeat = await attr(page, "data-beat");
      // A grid of slots: pick one; no name needed.
      await page.click('.quick button:has-text("Save")');
      await page.click('.save-slot[data-slot="2"] .save-open');
      await page.waitForSelector('.toast:has-text("Saved")');
      // Saving over a taken slot asks first.
      page.once("dialog", (d) => void d.accept());
      await page.click('.quick button:has-text("Save")');
      await page.click('.save-slot[data-slot="2"] .save-open');
      await page.waitForSelector('.toast:has-text("Saved")');
    });

    await check("load", page, async () => {
      const r = await nextBeat(page);
      if (r === "choices") await page.locator(".choice").first().click();
      await page.waitForFunction(
        (b) => document.querySelector(".play")?.getAttribute("data-beat") !== b,
        savedBeat,
      );
      await page.click('.quick button:has-text("Load")');
      await page.click('.save-slot[data-slot="2"] .save-open');
      await page.waitForFunction(
        (b) => document.querySelector(".play")?.getAttribute("data-beat") === b,
        savedBeat,
      );
    });

    await check("a save at a decision shows its buttons", page, async () => {
      for (let i = 0; i < 20; i++) {
        const r = await nextBeat(page);
        if (r === "choices") break;
        if (r === "end") throw new Error("ended before a decision");
      }
      const shown = await page.locator(".choice[data-exit] .label").allTextContents();
      await page.click('.quick button:has-text("Save")');
      await page.click('.save-slot[data-slot="3"] .save-open');
      await page.waitForSelector('.toast:has-text("Saved")');
      await page.click('.quick button:has-text("Load")');
      const slot = page.locator('.save-slot[data-slot="3"]');
      await slot.locator(".save-choice").first().waitFor();
      assert.deepEqual(await slot.locator(".save-choice").allTextContents(), shown);
      // Loading it comes back to the decision, buttons up.
      await slot.locator(".save-open").click();
      await page.locator(".choices").waitFor();
    });

    await check("history and rewind", page, async () => {
      await page.click('.quick button:has-text("History")');
      await page.waitForSelector(".history-entry");
      // History shows the choice (waited for: the entries render as they load).
      await page
        .locator(".chose", { hasText: `You chose: ${chose}` })
        .first()
        .waitFor({ timeout: 30_000 });
      await page.locator(".history-entry").first().click();
      await page.waitForFunction(
        () => document.querySelector(".play")?.getAttribute("data-depth") === "1",
      );
    });

    await check("what failed stays on screen until it's dealt with", page, async () => {
      let problems: unknown[] = [1, 2].map((n) => ({
        what: "picture",
        media: `m${n}`,
        why: "needs 1 to 3 input images",
        stopped: true,
      }));
      const asked: string[] = [];
      await page.route("**/problems", (r) => r.fulfill({ json: { problems } }));
      await page.route("**/problems/*", (r) => {
        asked.push(r.request().url().split("/").pop()!);
        problems = [];
        return r.fulfill({ json: {} });
      });
      // On every screen, the story's and its home alike.
      await toHome(page);
      await page.waitForSelector('.problem:has-text("2 pictures couldn\'t be made")');
      await page.click('.menu-item:text-is("Continue")');
      await page.waitForSelector('.problem:has-text("needs 1 to 3 input images")');
      // It doesn't go away by itself.
      await page.waitForTimeout(5500);
      assert.equal(await page.locator(".problem").count(), 1);
      if (shots) await page.screenshot({ path: join(shots, "problem.png") });
      await page.click("button[name=problems-retry]");
      await page.waitForSelector(".problem", { state: "detached" });
      assert.deepEqual(asked, ["retry"]);
      await page.unroute("**/problems");
      await page.unroute("**/problems/*");
    });

    await check("every place leads out to the game, whatever was open before", page, async () => {
      const inGame = async () => {
        await page.waitForSelector(".cover, .map, .edit-panel, .place", { state: "detached" });
        await page.waitForSelector(".play .dialog");
      };
      const bar = (name: string) => page.waitForSelector(`.place-bar h2:text-is("${name}")`);
      // One after another from the menu, then out: the game, not the place before.
      for (const chain of [
        ["Edit", "Map"],
        ["Setup", "Being made"],
        ["Map", "Edit"],
        ["Story home", "Preferences", "Setup"],
      ]) {
        for (const x of chain) {
          await fromMenu(page, x);
          await bar(x);
          await page.waitForSelector(".menu-sheet", { state: "detached" });
        }
        await page.locator(".place-bar .close").last().click();
        await inGame();
      }
      // The browser's own way back closes what's open too.
      await fromMenu(page, "Preferences");
      await bar("Preferences");
      await page.goBack();
      await inGame();
      // Nothing of the game shows under the menu, from the moment it opens.
      await page.click("button[name=menu]");
      const cover = page.locator(".cover");
      const solid = await cover.evaluate((e) => {
        const s = getComputedStyle(e);
        const r = e.getBoundingClientRect();
        return {
          color: s.backgroundColor,
          opacity: s.opacity,
          whole: r.width >= innerWidth && r.height >= innerHeight,
        };
      });
      assert.deepEqual(solid, { color: "rgb(8, 9, 12)", opacity: "1", whole: true });
      if (shots) {
        await page.waitForSelector(".menu-sheet .menu-item");
        await page.screenshot({ path: join(shots, "menu.png") });
      }
      await page.keyboard.press("Escape");
      await inGame();
    });

    await check("prefs persist through the API", page, async () => {
      await fromMenu(page, "Preferences");
      await page.locator("input[name=skip_unseen]").check();
      await page.keyboard.press("Escape");
      const handle = await page.evaluate(() => sessionStorage.getItem("yarner.handle"));
      // Saved in the background: asked until it's there.
      let saved: boolean | undefined;
      for (const until = Date.now() + 15_000; Date.now() < until; ) {
        const prefs = (await (await fetch(`${base}/api/s/${handle}/prefs`)).json()) as {
          skip_unseen?: boolean;
        };
        saved = prefs.skip_unseen;
        if (saved) break;
        await page.waitForTimeout(100);
      }
      assert.equal(saved, true);
    });

    await check("skip stops at a choice; auto moves on; hide", page, async () => {
      if (await page.locator(".choices").isVisible()) await page.locator(".choice").first().click();
      await page.waitForTimeout(150);
      await page.click('.quick button:has-text("Skip")');
      await page.waitForSelector(".choices", { timeout: 30_000 });
      await page.waitForSelector(".status .chip", { state: "detached" });
      await page.locator(".choice").first().click();
      await page.waitForTimeout(150);
      const where = `${await attr(page, "data-beat")}/${await attr(page, "data-line")}`;
      await page.keyboard.press("a");
      await page.waitForFunction(
        (w) => {
          const p = document.querySelector(".play");
          return `${p?.getAttribute("data-beat")}/${p?.getAttribute("data-line")}` !== w;
        },
        where,
        { timeout: 30_000 },
      );
      await page.keyboard.press("a");
      await page.keyboard.press("h");
      await page.waitForSelector(".play.hide-ui");
      await page.mouse.click(640, 200);
      await page.waitForSelector(".play:not(.hide-ui)");
    });

    await check("map in play mode: rewind along the path", page, async () => {
      for (let i = 0; i < 3; i++) {
        const r = await nextBeat(page);
        if (r === "choices") await page.locator(".choice").first().click();
        await page.waitForTimeout(100);
      }
      await page.keyboard.press("m");
      await page.waitForSelector(".map");
      await page.waitForFunction(() => {
        const c = document.querySelector(".map-canvas") as unknown as {
          yarnerNodes?: () => unknown[];
        };
        return (c?.yarnerNodes?.().length ?? 0) > 3;
      });
      type N = { id: string; pathIndex: number | null; x: number; y: number };
      const onScreenEarlier = async () => {
        const nodes = await page.evaluate(() =>
          (
            document.querySelector(".map-canvas") as unknown as {
              yarnerNodes: () => N[];
            }
          ).yarnerNodes(),
        );
        const last = Math.max(...nodes.map((x) => x.pathIndex ?? 0));
        // The latest earlier beat on the path that is visible, never the opening (the
        // next steps re-run where this lands: a re-run opening is a new one nobody has
        // played past, and the export then ends at it).
        return nodes
          .filter((n) => n.pathIndex !== null && n.pathIndex >= 1 && n.pathIndex < last)
          .filter((n) => n.x > 20 && n.x < 1260 && n.y > 80 && n.y < 680)
          .sort((a, b) => b.pathIndex! - a.pathIndex!)[0];
      };
      let target = await onScreenEarlier();
      if (!target) {
        await page.click('.map button:has-text("Fit")');
        // Fitted with a move: looked for until it's on screen.
        for (const until = Date.now() + 10_000; !target && Date.now() < until; ) {
          await page.waitForTimeout(100);
          target = await onScreenEarlier();
        }
      }
      assert.ok(target, "a beat on the path should be on screen");
      await page.mouse.click(target.x, target.y);
      if (shots) await page.screenshot({ path: join(shots, "map-picked.png") });
      await page.click("button[name=map-go]");
      await page.waitForSelector(".map", { state: "detached" });
      await page.waitForFunction(
        (id) => document.querySelector(".play")?.getAttribute("data-beat") === id,
        target.id,
      );
      assert.equal(await depth(page), target.pathIndex! + 1);
    });

    await check("skip: a second press turns it off, and the button shows it", page, async () => {
      const skip = page.locator('.quick button:has-text("Skip")');
      // Both presses at once: skipping can stop by itself (a choice, unread text) in between.
      await page.evaluate(() => {
        const b = [...document.querySelectorAll(".quick button")].find(
          (x) => x.textContent === "Skip",
        ) as HTMLButtonElement;
        b.click();
        b.click();
      });
      assert.equal(await skip.evaluate((b) => b.classList.contains("on")), false);
      assert.equal(await page.locator('.status .chip:has-text("Skipping")').count(), 0);
      // On, it looks on, even with the pointer still over it.
      await skip.hover();
      await page.evaluate(() =>
        (
          [...document.querySelectorAll(".quick button")].find(
            (x) => x.textContent === "Skip",
          ) as HTMLButtonElement
        ).click(),
      );
      // While on it settles on the accent (#e8c27a), not the plain hover colour; its
      // colour fades (0.15 s), and skipping can stop by itself (a choice) meanwhile.
      await at("Skip looks on while on", () =>
        page.waitForFunction(
          () => {
            const b = [...document.querySelectorAll(".quick button")].find(
              (x) => x.textContent === "Skip",
            ) as HTMLButtonElement;
            return (
              !b.classList.contains("on") || getComputedStyle(b).color === "rgb(232, 194, 122)"
            );
          },
          null,
          { timeout: 30_000 },
        ),
      );
      // Off if still on, checked and pressed in one go (skipping can stop by itself, at a
      // choice, between a check and a separate press, and the press then turns it back on).
      await skip.evaluate((b) => b.classList.contains("on") && (b as HTMLButtonElement).click());
      assert.equal(await skip.evaluate((b) => b.classList.contains("on")), false);
    });

    await check("edit mode: re-run", page, async () => {
      await page.keyboard.press("e");
      await page.waitForSelector(".edit-panel");
      // A full-screen dialog with tabs (portrait or landscape alike).
      const box = await page.locator(".edit-panel").boundingBox();
      assert.ok(box && box.x <= 0 && box.y <= 0 && box.width >= 1280 && box.height >= 720);
      await page.click('.edit-tabs [data-tab="setup"]');
      await page.waitForSelector('.edit-panel .card[data-prompt="story"]');
      // What's being made is in the menu, from here too; it says how writing has gone
      // (pushed with the queue ticks).
      await fromMenu(page, "Being made");
      await page.waitForSelector(".queue-panel [data-writing]");
      await page.keyboard.press("Escape");
      await page.waitForSelector(".queue-panel", { state: "detached" });
      // (Closed: back at the game, not in the editor it was opened from.)
      await page.waitForSelector(".edit-panel", { state: "detached" });
      await page.keyboard.press("e");
      await page.click('.edit-tabs [data-tab="screen"]');
      const epoch = Number(await attr(page, "data-epoch"));
      await page.click(".edit-panel button[name=redo]");
      await page.waitForFunction(
        (e) => Number(document.querySelector(".play")?.getAttribute("data-epoch")) > e,
        epoch,
      );
    });

    await check("edit mode: redo with a note", page, async () => {
      const epoch = Number(await attr(page, "data-epoch"));
      await page.fill("textarea[name=redo-note]", "Make it rain.");
      await page.click(".edit-panel button[name=redo]");
      await page.waitForFunction(
        (e) => Number(document.querySelector(".play")?.getAttribute("data-epoch")) > e,
        epoch,
      );
    });

    await check(
      "edit mode: try the picture on screen again, its prompt changed",
      page,
      async () => {
        await page.click('.edit-tabs [data-tab="screen"]');
        // The prompt it was made from, word for word (once its picture is made). A screen
        // showing a picture from Setup (uploaded: no prompt) is written again until one
        // shows a made picture (the mock picks either).
        for (let tries = 0; ; tries++) {
          await at("the picture's prompt block", () =>
            page.waitForSelector('.edit-panel .media-about:not([data-about=""])'),
          );
          if ((await page.getAttribute(".edit-panel .media-about", "data-about")) === "prompt")
            break;
          assert.ok(tries < 6, "no screen with a made picture after rewriting");
          const e = Number(await attr(page, "data-epoch"));
          await page.click(".edit-panel button[name=redo]");
          await page.waitForFunction(
            (e) => Number(document.querySelector(".play")?.getAttribute("data-epoch")) > e,
            e,
          );
        }
        await page.waitForSelector(".edit-panel textarea[name=media-prompt]");
        await at("try again enabled", () =>
          page.waitForSelector('.edit-panel button[name="media-retry"]:not([disabled])', {
            timeout: 60_000,
          }),
        );
        await at("the prompt text", () =>
          page.waitForFunction(
            () =>
              !!(
                document.querySelector(
                  ".edit-panel textarea[name=media-prompt]",
                ) as HTMLTextAreaElement | null
              )?.value.trim(),
            undefined,
            { timeout: 30_000 },
          ),
        );
        const before = await page.inputValue(".edit-panel textarea[name=media-prompt]");
        const epoch = Number(await attr(page, "data-epoch"));
        await page.fill(
          ".edit-panel textarea[name=media-prompt]",
          "A lighthouse at dawn, no people.",
        );
        await page.click('.edit-panel button[name="media-retry-prompt"]');
        // A new take, the old one kept to put back; the beat itself untouched.
        await at("the earlier take listed", () =>
          page.waitForSelector(".edit-panel .takes", { timeout: 60_000 }),
        );
        // On screen (a picture: the mock's "videos" are stills the browser won't play as
        // video, so a video screen never shows any take of it here).
        const video = await page
          .locator('.edit-panel .media-about h3:has-text("Video on screen")')
          .count();
        if (!video)
          await at("the new take on screen", () =>
            page.waitForFunction(
              () => !!document.querySelector('.scene .layer.on[src*="take="]'),
              undefined,
              { timeout: 60_000 },
            ),
          );
        assert.equal(Number(await attr(page, "data-epoch")), epoch);
        assert.equal(
          await page.inputValue(".edit-panel textarea[name=media-prompt]"),
          "A lighthouse at dawn, no people.",
        );
        await page.click('.edit-panel button[name="media-put-back"]');
        await at("the first take back", () =>
          page.waitForFunction(
            (p) =>
              (
                document.querySelector(
                  ".edit-panel textarea[name=media-prompt]",
                ) as HTMLTextAreaElement
              )?.value === p,
            before,
          ),
        );
      },
    );

    await check("edit mode: the story's settings, in play", page, async () => {
      await page.click('.edit-tabs [data-tab="settings"]');
      const order = page.locator(".edit-panel select[name=fill_order]");
      await order.waitFor();
      await order.selectOption("wide");
      await page.click('.edit-panel button:has-text("Save settings")');
      await page.waitForSelector('.toast:has-text("Settings saved")');
      await page.click('.edit-tabs [data-tab="screen"]');
    });

    await check("edit mode: delete after this, and this and after", page, async () => {
      await page.click('.edit-tabs [data-tab="screen"]');
      const depth = Number(await attr(page, "data-depth"));
      const here = await attr(page, "data-beat");
      page.once("dialog", (d) => void d.accept());
      await page.click(".edit-panel button[name=delete-after]");
      await at("deleted what came after", () =>
        page.waitForSelector('.toast:has-text("Deleted what came after")'),
      );
      assert.equal(await attr(page, "data-beat"), here);
      page.once("dialog", (d) => void d.accept());
      await page.click(".edit-panel button[name=delete-this]");
      await at("back one screen", () =>
        page.waitForFunction(
          (d) => Number(document.querySelector(".play")?.getAttribute("data-depth")) === d - 1,
          depth,
        ),
      );
      assert.notEqual(await attr(page, "data-beat"), here);
    });

    await check(
      "edit mode: edit the story prompt (the whole story, from now on)",
      page,
      async () => {
        await page.click('.edit-tabs [data-tab="setup"]');
        const card = page.locator('.edit-panel .card[data-prompt="story"]');
        await card.locator('button:has-text("Edit")').click();
        await card.locator("textarea").fill("A lighthouse keeper finds a door. It is raining now.");
        await card.locator('button:has-text("Save")').click();
        await page.waitForFunction(() =>
          document
            .querySelector('.edit-panel .card[data-prompt="story"] .prompt-text')
            ?.textContent?.includes("raining"),
        );
        await card.locator('button:has-text("History")').click();
        await page.waitForFunction(
          () =>
            document.querySelectorAll('.edit-panel .card[data-prompt="story"] .timeline li')
              .length >= 2,
        );
      },
    );

    await check("map in edit mode: jump anywhere", page, async () => {
      await page.keyboard.press("m");
      await page.waitForSelector(".map");
      // One switch, which stays as it was put.
      await page.check("input[name=map-all]");
      await page.locator(".place-bar .close").last().click();
      await page.waitForSelector(".map", { state: "detached" });
      await fromMenu(page, "Map");
      assert.equal(await page.isChecked("input[name=map-all]"), true);
      await page.waitForFunction(() => {
        const c = document.querySelector(".map-canvas") as unknown as {
          yarnerNodes?: () => unknown[];
        };
        return (c?.yarnerNodes?.().length ?? 0) > 3;
      });
      const nodes = await page.evaluate(() =>
        (
          document.querySelector(".map-canvas") as unknown as {
            yarnerNodes: () => {
              id: string;
              pathIndex: number | null;
              x: number;
              y: number;
            }[];
          }
        ).yarnerNodes(),
      );
      const target = nodes.find(
        (n) => n.pathIndex === null && n.x > 0 && n.x < 1280 && n.y > 60 && n.y < 700,
      );
      assert.ok(target, "a beat off the path should be on screen");
      await page.mouse.click(target.x, target.y);
      // Straight to editing it, from the map.
      await page.click("button[name=map-edit]");
      await page.waitForSelector(".map", { state: "detached" });
      await page.waitForFunction(
        (id) => document.querySelector(".play")?.getAttribute("data-beat") === id,
        target.id,
      );
      await page.waitForSelector(".edit-panel");
      await page.keyboard.press("e");
      await page.waitForSelector(".edit-panel", { state: "detached" });
    });

    let bundle = "";
    await check("export", page, async () => {
      await toHome(page);
      await page.waitForSelector(".home-card .story-title");
      await page.click('.menu-item:has-text("Export")');
      await page.fill("input[name=export-passphrase]", "bundle passphrase");
      await page.fill("input[name=export-confirm]", "bundle passphrase");
      const [download] = await Promise.all([
        page.waitForEvent("download"),
        page.click('.export button:has-text("Export")'),
      ]);
      assert.equal(download.suggestedFilename(), `${TITLE}.yarner`);
      bundle = join(data, "export.yarner");
      await download.saveAs(bundle);
      await page.waitForSelector('.report:has-text("beats")');
    });

    await check("lock and import the bundle", page, async () => {
      await page.keyboard.press("Escape");
      await fromMenu(page, "Lock");
      await page.waitForSelector(".title-screen");
      await page.click('[data-tab="import"]');
      await page.setInputFiles("input[name=bundle]", bundle);
      await page.fill("input[name=bundle-passphrase]", "bundle passphrase");
      await page.fill("input[name=import-passphrase]", "another passphrase");
      await page.fill("input[name=import-confirm]", "another passphrase");
      await page.click('form button[type=submit]:has-text("Import")');
      await page.waitForSelector(".home-card .story-title");
      assert.equal(await page.textContent(".story-title"), TITLE);
      // Nobody's saves come along, not even from the story it was exported from here.
      await page.waitForSelector('.menu-item:text-is("Load")[disabled]');
    });

    await check("write your own choice at a decision", page, async () => {
      await page.click('.menu-item:has-text("Start")');
      await page.waitForSelector(".play .dialog");
      for (let i = 0; i < 40; i++) {
        const r = await nextBeat(page);
        if (r === "choices") break;
        assert.notEqual(r, "end", "reached an ending before any decision");
      }
      const before = await attr(page, "data-beat");
      await page.click(".choice.own-open");
      await page.fill("textarea[name=own-choice]", "I climb onto the roof and shout for help");
      await page.press("textarea[name=own-choice]", "Enter");
      // Taken at once: the box closes and the choice shows as yours.
      await page.waitForSelector('.choice.own:has-text("I climb onto the roof")', {
        timeout: 30_000,
      });
      assert.equal(await page.locator("textarea[name=own-choice]").count(), 0);
      // It never moves on by itself: once its screen is ready, a tap takes it.
      const mine = page.locator(
        '.choice.own[data-state="ready"]:has-text("I climb onto the roof")',
      );
      await mine.waitFor({ timeout: 30000 }).catch(async (e) => {
        console.log(
          "own choice never got ready; choices:",
          await page.evaluate(() =>
            document.querySelector(".choices")?.outerHTML.replace(/<svg.*?<\/svg>/g, ""),
          ),
        );
        const diag = readFileSync(join(data, "diag.log"), "utf8").split("\n");
        console.log("server diag tail:\n" + diag.slice(-40).join("\n"));
        throw e;
      });
      await page.waitForTimeout(400);
      assert.equal(await attr(page, "data-beat"), before, "no auto-advance");
      await mine.click();
      await page.waitForFunction(
        (b) => document.querySelector(".play")?.getAttribute("data-beat") !== b,
        before,
        { timeout: 30000 },
      );
      // It's in the history as what I chose.
      await page.click('.quick button:has-text("History")');
      await page.waitForSelector('.history .chose:has-text("I climb onto the roof")');
      await page.keyboard.press("Escape");
      await toHome(page);
      await page.waitForSelector(".home-card .story-title");
    });

    await check(
      "on a phone in portrait: dialogue at the bottom, choices never over it",
      page,
      async () => {
        await page.setViewportSize({ width: 390, height: 844 });
        try {
          page.once("dialog", (d) => void d.accept());
          await page.click('.menu-item:has-text("Start")');
          await page.waitForSelector(".play .dialog");
          for (let i = 0; i < 40; i++) {
            const r = await nextBeat(page);
            if (r === "choices") break;
            assert.notEqual(r, "end", "reached an ending before any decision");
          }
          // A long list of long choices (more than the storyteller ever offers).
          await page.evaluate(() => {
            const list = document.querySelector(".choices")!;
            const first = list.querySelector(".choice")!;
            for (let i = 0; i < 4; i++) {
              const c = first.cloneNode(true) as HTMLElement;
              c.querySelector(".label")!.textContent =
                "Climb down the rotten ladder into the flooded cellar and look for the ledger, whatever the cost";
              list.insertBefore(c, first);
            }
          });
          const geo = await page.evaluate(() => {
            const r = (s: string) => document.querySelector(s)!.getBoundingClientRect();
            return {
              dialog: r(".dialog"),
              choices: r(".choices"),
              h: innerHeight,
              w: innerWidth,
            };
          });
          assert.ok(
            geo.dialog.bottom > geo.h - 90,
            `dialogue at the bottom (${geo.dialog.bottom} of ${geo.h})`,
          );
          assert.ok(geo.choices.bottom <= geo.dialog.top + 1, "choices sit above the dialogue");
          assert.ok(geo.choices.top >= 0, "choices stay on screen (they scroll)");
          assert.ok(geo.dialog.right <= geo.w + 1 && geo.dialog.left >= -1, "no sideways overflow");
        } finally {
          await page.setViewportSize({ width: 1280, height: 720 });
        }
        await toHome(page);
        await page.waitForSelector(".home-card .story-title");
      },
    );

    await check("the story list is home, and stays put on a refresh", page, async () => {
      await fromMenu(page, "All stories and movies");
      await page.waitForSelector(".title-screen .story-pick");
      await page.reload();
      await page.waitForSelector(".title-screen .story-pick");
      assert.equal(await page.evaluate(() => location.hash), "#/");
      await page.click(".title-screen .story-pick");
      await page.waitForSelector(".home-card .story-title");
      await page.reload();
      await page.waitForSelector(".home-card .story-title");
    });

    await check("a locked story sends you back to the title screen", page, async () => {
      await page.evaluate(async () => {
        await fetch(`/api/s/${sessionStorage.getItem("yarner.handle")}/lock`, { method: "POST" });
      });
      page.once("dialog", (d) => void d.accept());
      await page.click('.menu-item:has-text("Start")');
      await page.waitForSelector('.title-screen .notice:has-text("locked")');
      assert.equal(await page.evaluate(() => sessionStorage.length), 0);
      await page.fill("input[name=passphrase]", "another passphrase");
      await page.click(".title-screen form button[type=submit]");
      // The list is home, even for one story.
      await page.click(".title-screen .story-pick");
      await page.waitForSelector(".home-card .story-title");
    });

    await check("leave mid-story and Continue where you were", page, async () => {
      await page.evaluate(() => ((globalThis as { __yarnerMoves?: string[] }).__yarnerMoves = []));
      // "Start", or "Start over" if an earlier step played as a reader.
      page.once("dialog", (d) => void d.accept());
      await page.click('.menu-item:text-is("Start"), .menu-item:text-is("Start over")');
      await page.waitForFunction(() => document.querySelector(".play")?.getAttribute("data-beat"));
      for (let i = 0; i < 3; i++) {
        const before = await attr(page, "data-beat");
        if ((await nextBeat(page)) === "choices") {
          await page.locator('.choice[data-state="ready"]').first().click();
          await page.waitForFunction(
            (b) => document.querySelector(".play")?.getAttribute("data-beat") !== b,
            before,
          );
        }
      }
      // Partway through a beat's lines (the click may move on to the next beat: settled,
      // no move asked for and still on its way, and the same screen and line twice running).
      await page.locator(".dialog").click();
      const at = async () =>
        `${await attr(page, "data-beat")}/${await attr(page, "data-line")}/${await page.locator(".next-wait.asked").isVisible()}`;
      for (let was = "", until = Date.now() + 30_000; Date.now() < until; ) {
        const now = await at();
        if (now === was && now.endsWith("/false")) break;
        was = now;
        await page.waitForTimeout(300);
      }
      const beat = await attr(page, "data-beat");
      const line = await attr(page, "data-line");
      const was = `depth ${await attr(page, "data-depth")} next ${await attr(page, "data-next")}`;
      await toHome(page);
      await page.waitForSelector('.menu-item:text-is("Start over")');
      await page.click('.menu-item:text-is("Continue")');
      await page.waitForFunction(() => document.querySelector(".play")?.getAttribute("data-beat"));
      const now = `depth ${await attr(page, "data-depth")} next ${await attr(page, "data-next")}`;
      if ((await attr(page, "data-beat")) !== beat)
        console.log(
          `moves: ${JSON.stringify(await page.evaluate(() => (globalThis as { __yarnerMoves?: string[] }).__yarnerMoves))} left ${beat}`,
        );
      assert.equal(await attr(page, "data-beat"), beat, `left at ${was}, back at ${now}`);
      assert.equal(await attr(page, "data-line"), line);
      await toHome(page);
      await page.waitForSelector(".home-card .story-title");
    });

    await check("keep generating: start and stop a block from Setup", page, async () => {
      await fromMenu(page, "Setup");
      await page.selectOption('select[name="keep-hours"]', "2");
      await page.click('button[name="keep-start"]');
      await page.waitForSelector('.keep-state:has-text("left")');
      await page.click('button[name="keep-stop"]');
      await page.waitForSelector('.keep-state:has-text("Keep generating")');
      await toHome(page);
      await page.waitForSelector(".home-card .story-title");
    });

    await check(
      "new story from this setup: same setup, nothing played, old one kept",
      page,
      async () => {
        await page.click('.menu-item:has-text("New story from this setup")');
        await page.fill("input[name=copy-title]", "Copied lighthouse");
        await page.fill("input[name=copy-passphrase]", "copied setup pass");
        await page.fill("input[name=copy-confirm]", "copied setup pass");
        await page.click('.modal button:has-text("Create story")');
        await page.waitForSelector(".setup");
        await page.waitForFunction(
          () =>
            // As edited in play (for the whole story, from then on).
            document.querySelector<HTMLTextAreaElement>("textarea[name=prompt-story]")?.value ===
            "A lighthouse keeper finds a door. It is raining now.",
        );
        assert.equal(await page.inputValue("input[name=story-title]"), "Copied lighthouse");
        await page.waitForFunction(() =>
          [...document.querySelectorAll<HTMLTextAreaElement>("textarea[name=ref-use]")].some(
            (t) => t.value === "face only",
          ),
        );
        const loaded = await page
          .locator(".object-card .ref img")
          .first()
          .evaluate(
            (i: HTMLImageElement) =>
              new Promise<boolean>((ok) =>
                i.complete ? ok(i.naturalWidth > 0) : (i.onload = () => ok(i.naturalWidth > 0)),
              ),
          );
        assert.ok(loaded, "the copied reference picture loads");
        // Nothing played in it yet.
        assert.match(await page.locator('button[name="start"]').innerText(), /Start the story/);
        // Back to the original, which is as it was.
        await toHome(page);
        await fromMenu(page, "All stories and movies");
        await page.click(`.title-screen .story-pick:has-text("${TITLE}")`);
        await page.waitForSelector(".home-card .story-title");
        assert.equal(await page.locator(".home-card .story-title").innerText(), TITLE);
      },
    );

    await check("Load from the story home, and Edit from there", page, async () => {
      await fromMenu(page, "Edit");
      await page.waitForSelector(".edit-panel");
      await page.waitForFunction(() => document.querySelector(".play")?.getAttribute("data-beat"));
      await page.click(".edit-panel .close");
      await page.click('.quick button:has-text("Save")');
      await page.click('.save-slot[data-slot="2"] .save-open');
      await page.waitForSelector('.toast:has-text("Saved")');
      await toHome(page);
      await page.click('.menu-item:text-is("Load")');
      await page.click('.save-slot[data-slot="2"] .save-open');
      await page.waitForFunction(() => document.querySelector(".play")?.getAttribute("data-beat"));
      await fromMenu(page, "Edit");
      await page.waitForSelector(".edit-panel");
      await toHome(page);
      await page.waitForSelector(".home-card .story-title");
    });

    await check("mark a story finished, and carry on writing it", page, async () => {
      const finished = () =>
        page.evaluate(async () => {
          const h = sessionStorage.getItem("yarner.handle");
          return (await (await fetch(`/api/s/${h}`)).json()).finished as boolean;
        });
      await page.click('.menu-item:text-is("Mark finished")');
      await page.waitForSelector('.menu-item:text-is("Carry on writing")');
      assert.equal(await finished(), true);
      // Kept: still finished on a fresh look.
      await page.reload();
      await page.waitForSelector('.home-card .menu-item:text-is("Carry on writing")');
      await page.click('.menu-item:text-is("Carry on writing")');
      await page.waitForSelector('.menu-item:text-is("Mark finished")');
      assert.equal(await finished(), false);
    });

    // A movie: its own thing (not a story), made whole in the background, watched as one film.
    const MOVIE = "Night Ferry";
    const RADIO = "Night Radio";
    const CHAT = "Power Cut";
    let movieBundle = "";
    const movieApi = async (method: string, path: string, body?: unknown, type?: string) =>
      page.evaluate(
        async ([method, path, body, type]) => {
          const h = sessionStorage.getItem("yarner.handle");
          const r = await fetch(`/api/s/${h}${path}`, {
            method,
            headers: body === undefined ? {} : { "content-type": type ?? "application/json" },
            body:
              body === undefined
                ? undefined
                : type
                  ? new Uint8Array(body as number[])
                  : JSON.stringify(body),
          });
          const t = await r.text();
          if (!r.ok) throw new Error(`${path}: ${r.status} ${t}`);
          return t ? JSON.parse(t) : {};
        },
        [method, path, body, type] as const,
      );

    await check("a movie needs a picture of each one in it before it starts", page, async () => {
      await fromMenu(page, "All stories and movies");
      await page.click('[data-tab="new"]');
      await page.click('.kind-option[name="kind-movie"]');
      await page.fill("input[name=title]", MOVIE);
      await page.fill("input[name=new-passphrase]", "movie passphrase");
      await page.fill("input[name=confirm]", "movie passphrase");
      await page.click('button:has-text("Create movie")');
      await page.waitForSelector(".setup");
      // A movie's setup: its own words and settings, nothing of a story's.
      await page.waitForSelector('.setup h2:has-text("The movie")');
      await page.waitForSelector('.setup h2:has-text("Cast, places and things")');
      await page.waitForSelector("input[name=min_minutes]");
      assert.equal(await page.locator("select[name=kind]").count(), 0);
      for (const story of ["picture_gap", "choice_max", "min_beats", "voices", "sounds"])
        assert.equal(await page.locator(`input[name=${story}]`).count(), 0, story);
      assert.equal(await page.locator("select[name=fill_order]").count(), 0);
      assert.equal(await page.locator("select[name=narrator]").count(), 0);
      await page.fill("textarea[name=prompt-story]", "A deckhand and a stowaway on a night ferry.");
      await page.locator("input[name=story-title]").focus();
      await page.waitForSelector(
        '.prompt-field:has(textarea[name=prompt-story]) .save-state:has-text("Saved")',
      );
      const { id } = (await movieApi("POST", "/object", {
        name: "Jonas",
        description: "the deckhand",
        refs: [],
        talks: true,
        anchor: null,
      })) as { id: string };
      await page.reload();
      await at("the note naming who has no picture", () =>
        page.waitForSelector('.need-pictures:has-text("Jonas")'),
      );
      // A movie's setup: no picture guide, one voice clip each, one way in.
      assert.equal(await page.locator("textarea[name=prompt-media]").count(), 0);
      assert.equal(await page.locator(".voice .delivery").count(), 1);
      assert.equal(await page.locator("button[name=delivery-add]").count(), 0);
      assert.match(await page.locator("button[name=start]").innerText(), /Watch the movie/);
      await page.waitForSelector('.keep-state:has-text("Make the whole movie now")');
      await page.click("button[name=start]");
      await page.waitForSelector('.toast:has-text("needs a reference picture")');
      assert.equal(await page.locator(".film").count(), 0, "the movie didn't start");
      const pic = (await movieApi(
        "POST",
        `/media?caption=Jonas&objects=Jonas`,
        [...png(8, 8, [90, 120, 160])],
        "image/png",
      )) as { id: string };
      await movieApi("POST", "/object", {
        id,
        name: "Jonas",
        description: "the deckhand",
        refs: [{ media: pic.id, caption: "Jonas", use_for: "face only" }],
        talks: true,
        anchor: null,
      });
      await page.reload();
      await page.waitForSelector("textarea[name=prompt-story]");
      assert.equal(await page.locator(".need-pictures").count(), 0);
    });

    await check("a movie is made in the background until it's done", page, async () => {
      await page.fill("input[name=movie-min]", "0.5");
      await page.fill("input[name=movie-max]", "1");
      await page.locator("input[name=movie-max]").blur();
      await page.click('button[name="keep-start"]');
      await page.waitForSelector('.keep-state:has-text("Making the whole movie")');
      const deadline = Date.now() + 90_000;
      for (;;) {
        const f = (await movieApi("GET", "/film")) as {
          clips: { status: string }[];
          ended: boolean;
        };
        if (f.ended && f.clips.every((c) => c.status === "ready")) break;
        assert.ok(Date.now() < deadline, `not done: ${JSON.stringify(f).slice(0, 300)}`);
        await page.waitForTimeout(500);
      }
    });

    await check("a movie plays as one film: step, the map, jump", page, async () => {
      const f = (await movieApi("GET", "/film")) as { clips: { join: string }[] };
      await page.click("button[name=start]");
      await page.waitForSelector(".film .film-video.on[src]");
      const segs = page.locator(".film-bar .seg");
      await at("one segment per clip", async () => {
        await page.waitForFunction(
          (n) => document.querySelectorAll(".film-bar .seg").length === n,
          f.clips.length,
        );
      });
      assert.ok(f.clips.length >= 4, `${f.clips.length} clips`);
      assert.equal(
        await page.locator(".film-bar .seg.joined").count(),
        f.clips.filter((c) => c.join === "continue").length,
      );
      const here = () =>
        page.evaluate(() =>
          [...document.querySelectorAll(".film-bar .seg")].findIndex((s) =>
            s.classList.contains("here"),
          ),
        );
      assert.equal(await here(), 0);
      // Step: auto off, the next clip waits for a tap.
      await page.locator(".film-hud input[type=checkbox]").uncheck();
      await page.click('.film-hud button:text-is("▶")');
      await page.waitForFunction(() =>
        document.querySelectorAll(".film-bar .seg")[1]?.classList.contains("here"),
      );
      // The map: a clip tapped is where you are.
      await segs.nth(3).click();
      await page.waitForFunction(() =>
        document.querySelectorAll(".film-bar .seg")[3]?.classList.contains("here"),
      );
      assert.equal(await here(), 3);
      await page.click('.film-hud button:text-is("◀")');
      assert.equal(await here(), 2);
    });

    await check("a movie seeks within a clip on its bar", page, async () => {
      // Two thirds into the third clip's segment: that clip, part way in.
      const seg = page.locator(".film-bar .seg").nth(2);
      const box = (await seg.boundingBox())!;
      await page.mouse.click(box.x + box.width * 0.66, box.y + box.height / 2);
      await page.waitForFunction(() =>
        document.querySelectorAll(".film-bar .seg")[2]?.classList.contains("here"),
      );
      await at("the clip on screen part way in", () =>
        page.waitForFunction(() => {
          const v = document.querySelector(".film .film-video.on") as HTMLVideoElement | null;
          return !!v && v.currentTime > 0.5;
        }),
      );
      // The scene's title never sits over the film.
      await page.waitForTimeout(3000);
      assert.equal(await page.locator(".film .film-scene").count(), 0);
    });

    await check(
      "a movie's clip is edited from the player: its prompt, filmed again",
      page,
      async () => {
        await fromMenu(page, "Edit");
        await page.waitForSelector('.edit-panel [data-tab="screen"]:has-text("This clip")');
        await page.click('.edit-panel [data-tab="screen"]');
        await page.waitForSelector('.edit-panel .media-about[data-about="prompt"]');
        assert.match(
          await page.locator(".edit-panel .media-about h3").innerText(),
          /this clip's video/i,
        );
        const prompt = page.locator(".edit-panel textarea[name=media-prompt]");
        await prompt.fill(`${await prompt.inputValue()}
Slow push in.`);
        await page.click('.edit-panel button[name="media-retry-prompt"]');
        await page.waitForSelector('.toast:has-text("Making it again with your prompt")');
        // The setup has no picture guide in a movie; the queue is there with the GPU control.
        await page.click('.edit-panel [data-tab="setup"]');
        await page.waitForSelector('.edit-panel [data-prompt="story"]');
        assert.equal(await page.locator('.edit-panel [data-prompt="media"]').count(), 0);
        await fromMenu(page, "Being made");
        await page.waitForSelector(".queue-panel .keep");
        await page.keyboard.press("Escape");
        // Out of there is the film, not the editing.
        await page.waitForSelector(".queue-panel", { state: "detached" });
        await page.waitForSelector(".edit-panel", { state: "detached" });
      },
    );

    await check("a movie downloads as one mp4", page, async () => {
      await toHome(page);
      const [download] = await Promise.all([
        page.waitForEvent("download"),
        page.click(".home-card a[name=download]"),
      ]);
      const out = join(data, "movie.mp4");
      await download.saveAs(out);
      const bytes = readFileSync(out);
      assert.equal(bytes.subarray(4, 8).toString("latin1"), "ftyp");
      assert.ok(bytes.length > 1000, `${bytes.length} bytes`);
      await page.waitForSelector(".home-card .story-title");
      // A movie's own home: how much is made, watching, no story things (saves, playing).
      await page.waitForSelector('.home-card [name=made]:has-text("clips")');
      await page.waitForSelector('.menu-item:has-text("Continue watching")');
      await page.waitForSelector('.menu-item:has-text("Watch from the start")');
      await page.waitForSelector('.menu-item:has-text("Delete movie")');
      for (const story of ["Load", "Start over", "New story from this setup"])
        assert.equal(await page.locator(`.menu-item:text-is("${story}")`).count(), 0, story);
    });

    await check("a movie exports to a file", page, async () => {
      await page.click('.menu-item:has-text("Export")');
      await page.fill("input[name=export-passphrase]", "movie bundle passphrase");
      await page.fill("input[name=export-confirm]", "movie bundle passphrase");
      const [download] = await Promise.all([
        page.waitForEvent("download"),
        page.click('.export button:has-text("Export")'),
      ]);
      movieBundle = join(data, "movie.yarner");
      await download.saveAs(movieBundle);
      await page.keyboard.press("Escape");
    });

    await check(
      "a radio station: songs, a reaction before moving on, requests, the library",
      page,
      async () => {
        await fromMenu(page, "All stories and movies");
        await page.click('[data-tab="new"]');
        await page.click('.kind-option[name="kind-radio"]');
        await page.fill("input[name=title]", RADIO);
        await page.fill("input[name=new-passphrase]", "radio passphrase");
        await page.fill("input[name=confirm]", "radio passphrase");
        await page.click('button:has-text("Create station")');
        await page.waitForSelector('.radio-setup h2:has-text("The vibe")');
        await page.fill("textarea[name=prompt-story]", "Rainy-night city pop, 80s Tokyo.");
        await page.click('.radio-setup h2:has-text("Songs")');
        await page.waitForSelector(
          '.prompt-field:has(textarea[name=prompt-story]) .save-state:has-text("Saved")',
        );
        await page.click('.place-bar button:has-text("Listen")');
        // The first song, once made.
        await page.click("button.next-song");
        await page.waitForSelector(".now-playing h1.song-title", { timeout: 60_000 });
        const first = await page.textContent(".now-playing h1.song-title");
        // Picked from the library, the song on now starts over.
        await page.evaluate(() => {
          const a = document.querySelector(".radio-audio")!;
          a.addEventListener("loadstart", () => a.setAttribute("data-again", ""), { once: true });
        });
        await page.click("button.open-library");
        await page.click(".song-row.playing");
        await page.waitForSelector(".radio-audio[data-again]", { state: "attached" });
        // Moving on asks how it went first.
        await page.click("button.next-song");
        // The dialog has the keyboard: focus is in it, and the page behind takes none.
        await page.waitForSelector('.modal [data-reaction="liked"]');
        const behind = () =>
          page.evaluate(() => ({
            inside: !!document.activeElement?.closest(".modal"),
            inert: document.getElementById("app")!.inert,
          }));
        assert.deepEqual(await behind(), { inside: true, inert: true });
        await page.click('[data-reaction="liked"]');
        assert.deepEqual(await behind(), { inside: false, inert: false });
        await page.waitForFunction(
          (t) => {
            const n = document.querySelector(".now-playing h1.song-title")?.textContent;
            return !!n && n !== t;
          },
          first,
          { timeout: 60_000 },
        );
        // A request plays next once made.
        await page.fill("input[name=request]", "a song about the harbor at dawn");
        await page.click('.request button:has-text("Request")');
        await page.click("button.next-song");
        await page.click('[data-reaction="no_opinion"]');
        // The library lists every song; pick two and delete them.
        await page.click("button.open-library");
        await page.waitForFunction(() => document.querySelectorAll(".song-row").length >= 3, null, {
          timeout: 60_000,
        });
        await page.click(".library .select-toggle");
        const rows = page.locator(".song-row");
        const picked = [
          await rows.nth(0).getAttribute("data-song"),
          await rows.nth(1).getAttribute("data-song"),
        ];
        await page.click(`.song-row[data-song="${picked[0]}"]`);
        await page.click(`.song-row[data-song="${picked[1]}"]`);
        page.once("dialog", (d) => void d.accept());
        await page.click('.library button.delete-songs:has-text("Delete (2)")');
        // Gone (the station may write new ones in their place: songs ready ahead).
        await page.waitForFunction(
          (ids) => ids.every((id) => !document.querySelector(`.song-row[data-song="${id}"]`)),
          picked,
        );
        await page.click('.library-top button:has-text("Close")');
        await toHome(page);
        await page.waitForSelector('.home-card .menu-item:text-is("Listen")');
      },
    );

    await check(
      "a chat: a group in person, the live picture, a picture asked for, undo, the album",
      page,
      async () => {
        await fromMenu(page, "All stories and movies");
        await page.click('[data-tab="new"]');
        await page.click('.kind-option[name="kind-chat"]');
        await page.fill("input[name=title]", CHAT);
        await page.fill("input[name=new-passphrase]", "chat passphrase");
        await page.fill("input[name=confirm]", "chat passphrase");
        await page.click('button:has-text("Create chat scenario")');
        await page.fill("textarea[name=prompt-story]", "The lights went out in the stairwell.");
        await page.fill("textarea[name=prompt-you_name]", "Sam");
        for (const name of ["Ottoline", "Piet"]) {
          await page.fill("input[name=new-object-name]", name);
          await page.fill("textarea[name=new-object-description]", "Lives upstairs.");
          await page.click('.new-object button:has-text("Add")');
          await page.waitForFunction(
            (n) =>
              [...document.querySelectorAll<HTMLInputElement>("input[name=object-name]")].some(
                (x) => x.value === n,
              ),
            name,
          );
        }
        await page.click("button[name=style-in_person]");
        await page.click("button[name=start]");
        // They write first, and the first live picture comes.
        await page.waitForSelector(".turn .msg");
        await page.waitForSelector(".live img[data-live]");
        // Something done and said in one message.
        await page.click("button[name=tools]");
        await page.click("button[name=doing]");
        const typing: import("playwright").WebSocket[] = [];
        page.on("websocket", (w) => {
          if (w.url().endsWith("/typing")) typing.push(w);
        });
        await page.fill("input[name=do]", "lights a candle");
        await page.fill("textarea[name=say]", "Hello everyone");
        // While something is being typed, the server is told (nothing starts then). (From the
        // one box to the other it's told anew.)
        await page.waitForTimeout(500);
        assert.equal(typing.filter((w) => !w.isClosed()).length, 1, "the typing socket is open");
        await page.click("button[name=send]");
        await page.waitForSelector('.turn.mine em:has-text("lights a candle")');
        assert.equal(typing.filter((w) => !w.isClosed()).length, 0, "and closed once it's sent");
        await page.waitForSelector('.turn.mine em:has-text("lights a candle")');
        await page.waitForSelector('.turn .who:has-text("Piet")');
        // A suggested reply goes in the box, to change or send.
        await page.click(".chat-chip >> nth=1");
        assert.equal(await page.inputValue("textarea[name=say]"), "Really?");
        await page.click("button[name=clear]");
        assert.equal(await page.inputValue("textarea[name=say]"), "");
        await page.click(".chat-chip >> nth=1");
        await page.click("button[name=tools]");
        await page.click("button[name=want-image]");
        await page.click("button[name=send]");
        await page.waitForSelector(".shot img");
        assert.equal(await page.locator(".turn.mine").count(), 2);
        // The last one made is the one in the main place.
        const sent = await page.locator(".shot").last().getAttribute("data-media");
        await page.waitForSelector(`.live img[data-live="${sent}"]`);
        // Undone: it's back in the box, the picture stays in the album.
        await page.click("button[name=tools]");
        await page.click("button[name=undo]");
        await page.waitForFunction(() => document.querySelectorAll(".turn.mine").length === 1);
        assert.equal(await page.inputValue("textarea[name=say]"), "Really?");
        await page.locator("button[name=menu]").last().click();
        await page.click("button[name=album]");
        await page.click('[data-album="picture"]');
        await page.waitForSelector(".album-item.off img");
        await page.keyboard.press("Escape");
        await page.click("button[name=tools]");
        await page.click("button[name=redo]");
        await page.waitForSelector(".shot img");
        // Another answer, the first kept beside it.
        await page.locator(".turn .msg p").last().click();
        await page.click("button[name=retry]");
        await page.waitForSelector('.turn-tools:has-text("2/2")');
        // A private note, to one of them.
        await page.locator("button[name=menu]").last().click();
        await page.click("button[name=people]");
        await page.fill("textarea[name=note-text]", "You have the spare key.");
        await page.click('button:has-text("Tell them")');
        await page.waitForSelector('.note:has-text("spare key")');
        await page.keyboard.press("Escape");
        // Renamed, and the menu says neither that nor the scenario's title.
        await page.locator("button[name=menu]").last().click();
        await page.click("button[name=rename]");
        await page.fill("input[name=chat-name]", "Lamp talk");
        await page.click('.form button:text-is("Save")');
        await page.waitForSelector("input[name=chat-name]", { state: "detached" });
        await page.locator("button[name=menu]").last().click();
        await page.waitForSelector(".menu-sheet button[name=rename]");
        assert.ok(!(await page.textContent(".menu-sheet"))!.includes("Lamp talk"));
        assert.equal(await page.locator(".menu-title").count(), 0);
        await page.keyboard.press("Escape");
        // Someone made on the spot is in the chat at once.
        await page.locator("button[name=menu]").last().click();
        await page.click("button[name=people]");
        await page.click("button[name=someone-new]");
        await page.fill("input[name=new-name]", "Nadia");
        await page.fill("textarea[name=new-about]", "Runs the night bakery.");
        await page.click("button[name=bring-in]");
        await page.waitForSelector('.people [data-person="Nadia"]:has-text("Leaves")');
        await page.keyboard.press("Escape");
        await page.waitForSelector('.chat-log:has-text("Nadia joined")');
        assert.ok(!(await page.textContent(".chat-log"))!.includes("spare key"));
        // The menu hides all of it at once, from under a picture opened from the album too.
        await page.locator("button[name=menu]").last().click();
        await page.click("button[name=album]");
        await page.click(".album-item:has(img)");
        await page.waitForSelector(".chat-media img");
        await page.locator("button[name=menu]").last().click();
        await page.waitForSelector(".menu-sheet .menu-item");
        const seen = await page.evaluate(() => {
          const cover = document.querySelector<HTMLElement>(".modal-back.cover:has(.menu-sheet)")!;
          const css = getComputedStyle(cover);
          const over: string[] = [];
          for (let x = 2; x < innerWidth; x += 20)
            for (let y = 2; y < innerHeight; y += 20) {
              const el = document.elementFromPoint(x, y);
              if (!el || !cover.contains(el)) over.push(`${x},${y}`);
            }
          return { over, back: css.backgroundColor, opacity: css.opacity };
        });
        assert.deepEqual(seen, { over: [], back: "rgb(8, 9, 12)", opacity: "1" });
        await page.click('.menu-item:has-text("Back to the chat")');
        await page.waitForSelector(".chat-media", { state: "detached" });
        // Found, and shown in its place.
        await page.locator("button[name=menu]").last().click();
        await page.click("button[name=search]");
        await page.fill("input[name=chat-search]", "hello");
        await page.click(".chat-rows .chat-row >> nth=-1");
        await page.waitForSelector(".turn.found");
        // A video of the moment, asked of nobody: it's from nobody, and goes up.
        await page.click("button[name=tools]");
        await page.click("button[name=video-now]");
        await page.waitForSelector(".live video");
        // The line under it, dragged; and all text smaller: both still so on the next visit.
        const tall = () =>
          page.evaluate(() => document.querySelector(".live")!.getBoundingClientRect().height);
        const was = await tall();
        const line = (await page.locator(".live-edge").boundingBox())!;
        const x = line.x + line.width / 2;
        await page.mouse.move(x, line.y + 1);
        await page.mouse.down();
        await page.mouse.move(x, line.y - 79, { steps: 4 });
        await page.mouse.up();
        assert.ok(Math.abs(was - 80 - (await tall())) < 4, `${was} to ${await tall()}`);
        await fromMenu(page, "Text size");
        await page.fill("input[name=text_size]", "80");
        await page.reload();
        await page.waitForSelector(".live video");
        const font = () => page.evaluate(() => getComputedStyle(document.body).fontSize);
        assert.equal(await font(), "12px");
        assert.ok(Math.abs(was - 80 - (await tall())) < 4, "as tall as it was left");
        // (Two numbers, nothing of the chat; as new for the checks after this one.)
        assert.deepEqual(await page.evaluate(() => Object.keys(localStorage).sort()), [
          "yarner.live-height",
          "yarner.text-size",
        ]);
        await page.evaluate(() => localStorage.clear());
        await page.reload();
        await page.waitForSelector(".turn.mine");
        // It's on its scenario's home, and opens where it was.
        await toHome(page);
        await page.click(".chat-row");
        await page.waitForSelector(".turn.mine");
        await toHome(page);
      },
    );

    await check("the telemetry log holds nothing of the story", page, async () => {
      const diag = readFileSync(join(data, "diag.log"), "utf8");
      assert.match(diag, /event="?beat/, "beats are logged");
      assert.match(diag, /event="?text/, "text timings are logged");
      // Story words: the title, the passphrase, the reader's own words, the mock's
      // lines, places and speakers, the style.
      for (const s of [
        TITLE,
        PASS,
        "I climb onto the roof",
        "eleven winters",
        "the tide does not knock",
        "old pier",
        "clifftop",
        "Mara",
        "watercolor",
        MOVIE,
        "stowaway",
        "Jonas",
        RADIO,
        "city pop",
        "harbor at dawn",
        CHAT,
        "stairwell",
        "Ottoline",
        "candle",
        "spare key",
      ])
        assert.ok(!diag.toLowerCase().includes(s.toLowerCase()), `diag log mentions "${s}"`);
    });

    await check("nothing kept in browser storage", page, async () => {
      const s = await page.evaluate(async () => ({
        local: localStorage.length,
        session: Object.keys(sessionStorage),
        dbs: (await indexedDB.databases()).length,
        caches: (await caches.keys()).length,
      }));
      // Only opaque handles: the open story's, and the story list's.
      const extra = s.session.filter(
        (k) => k !== "yarner.handle" && k !== "yarner.opened" && !k.startsWith("yarner.line."),
      );
      assert.deepEqual({ ...s, session: extra }, { local: 0, session: [], dbs: 0, caches: 0 });
    });

    await check("a story the server locks leaves the list; the one open stays", page, async () => {
      const s = await page.evaluate(() => ({
        handle: sessionStorage.getItem("yarner.handle"),
        opened: JSON.parse(sessionStorage.getItem("yarner.opened") ?? "[]") as string[],
      }));
      const other = s.opened.find((h) => h !== s.handle);
      assert.ok(s.handle && other, `two stories on the list: ${JSON.stringify(s)}`);
      // The server locks the other (as it does a story left idle).
      // A page still connected to it is cut off.
      const cut = await page.evaluate(async (h) => {
        const ws = new WebSocket(`${location.origin.replace("http", "ws")}/api/s/${h}/ws`);
        await new Promise((ok, no) => ((ws.onopen = ok), (ws.onerror = no)));
        const closed = new Promise<boolean>((ok) => {
          ws.onclose = () => ok(true);
          setTimeout(() => ok(false), 8000);
        });
        await fetch(`/api/s/${h}/lock`, { method: "POST" });
        return closed;
      }, other!);
      assert.ok(cut, "still connected to a locked story");
      // A fresh page on the open story: the list is asked for again (2026-12-05: asking
      // about the locked one forgot the story being watched).
      await page.reload();
      await page.evaluate(() => {
        location.hash = "#/home";
      });
      await fromMenu(page, "All stories and movies");
      await at("the open story on the list", () =>
        page.waitForSelector(`.title-screen .story-pick:has-text("${RADIO}")`),
      );
      assert.equal(
        await page.locator('.notice:has-text("locked")').count(),
        0,
        "told it was locked",
      );
      // The locked one leaves the tab's list once the server has said so.
      await page.waitForFunction(
        (h) =>
          !(JSON.parse(sessionStorage.getItem("yarner.opened") ?? "[]") as string[]).includes(h),
        other!,
        { timeout: 10_000 },
      );
      const left = await page.evaluate(() => ({
        handle: sessionStorage.getItem("yarner.handle"),
        opened: JSON.parse(sessionStorage.getItem("yarner.opened") ?? "[]") as string[],
      }));
      assert.deepEqual(left, { handle: s.handle, opened: s.opened.filter((h) => h !== other) });
    });

    // The read-only player: the same client on a static host, no server, the export file.
    const host = await staticHost();
    const player = await browser.newPage({
      viewport: { width: 1280, height: 720 },
    });
    const playerErrors: string[] = [];
    player.on("pageerror", (e) => playerErrors.push(e.message));
    player.on("console", (m) => process.env.DEBUG_PLAYER && console.log(`[player] ${m.text()}`));
    player.on(
      "requestfailed",
      (r) => process.env.DEBUG_PLAYER && console.log(`[player] failed ${r.url()}`),
    );
    try {
      await check("static player: only 'Play a file' without a server", player, async () => {
        await player.goto(host.url);
        await player.waitForSelector('[data-tab="file"].on');
        assert.equal(await player.locator(".tabs button").count(), 1);
      });

      await check("static player: wrong passphrase is refused", player, async () => {
        await player.setInputFiles("input[name=story-file]", bundle);
        await player.fill("input[name=file-passphrase]", "not the passphrase");
        await player.click("form button[type=submit]");
        await player.waitForSelector("#toasts .toast", { timeout: 60000 });
        const msg = await player.textContent("#toasts");
        assert.ok(msg?.includes("wrong passphrase"), `toast: ${msg}`);
      });

      await check("static player: plays the exported story", player, async () => {
        await player.fill("input[name=file-passphrase]", "bundle passphrase");
        await player.click("form button[type=submit]");
        await player.waitForSelector(".home-card .story-title");
        assert.equal(await player.textContent(".story-title"), TITLE);
        assert.equal(await player.locator('.menu-item:has-text("Delete")').count(), 0);
        await player.click('.menu-item:has-text("Start")');
        await player.waitForSelector(".play .dialog");
        let moved = 0;
        for (let i = 0; i < 40 && moved < 4; i++) {
          const r = await nextBeat(player);
          if (r === "moved") moved++;
          else if (r === "choices") {
            const open = player.locator(".choices button.choice:not([disabled])");
            if ((await open.count()) === 0) {
              // Past where anyone played before exporting: the copy says so.
              await player.waitForSelector('.choices-note:has-text("ends here")');
              break;
            }
            await open.first().click();
            moved++;
            await player.waitForTimeout(100);
          } else break;
        }
        assert.ok(moved >= 2, `moved ${moved}`);
        // Nothing of the author's in its menu.
        await player.click("button[name=menu]");
        await player.waitForSelector(".menu-sheet .menu-item");
        for (const x of ["Edit", "Steer", "Being made", "Setup"])
          assert.equal(await player.locator(`.menu-item:text-is("${x}")`).count(), 0, x);
        await player.keyboard.press("Escape");
        // Every picture on screen (if any: read as it is, not waited for) is from memory.
        const imgs = await player
          .locator(".scene img")
          .evaluateAll((is) => is.map((i) => i.getAttribute("src") ?? ""));
        for (const img of imgs)
          assert.ok(
            !img || img.startsWith("blob:") || img.startsWith("data:"),
            `scene from memory: ${img}`,
          );
      });

      await check("static player: a movie plays as one film", player, async () => {
        await player.goto(host.url);
        await player.waitForSelector('[data-tab="file"].on');
        await player.setInputFiles("input[name=story-file]", movieBundle);
        await player.fill("input[name=file-passphrase]", "movie bundle passphrase");
        await player.click("form button[type=submit]");
        await player.waitForSelector(".home-card .story-title");
        await player.click('.menu-item:has-text("Watch the movie")');
        await player.waitForSelector(".film .film-video.on[src^='blob:']");
        await at("the whole film on the bar", () =>
          player.waitForFunction(
            () => document.querySelectorAll(".film-bar .seg").length >= 4,
            null,
            {
              timeout: 30_000,
            },
          ),
        );
        await player.locator(".film-hud input[type=checkbox]").uncheck();
        await player.click('.film-hud button:text-is("▶")');
        await player.waitForFunction(() =>
          document.querySelectorAll(".film-bar .seg")[1]?.classList.contains("here"),
        );
        // Joining clips into one mp4 needs the server.
        assert.equal(await player.locator("a[name=download]").count(), 0);
      });

      await check("static player: nothing kept in browser storage", player, async () => {
        const st = await player.evaluate(async () => ({
          local: localStorage.length,
          session: sessionStorage.length,
          dbs: (await indexedDB.databases()).length,
          caches: (await caches.keys()).length,
        }));
        assert.deepEqual(st, { local: 0, session: 0, dbs: 0, caches: 0 });
      });
      assert.deepEqual(playerErrors, [], "no player page errors");
    } finally {
      await player.close();
      host.close();
    }

    // Slow generation: screens come whole (text and picture together).
    const slowData = mkdtempSync(join(tmpdir(), "yarner-e2e-slow-"));
    const slowPort = await freePort();
    const slow = spawn(
      bin,
      [
        "--mock",
        "--mock-scale",
        "0.2",
        "--data",
        slowData,
        "--client",
        join(client, "dist"),
        "--bind",
        `127.0.0.1:${slowPort}`,
      ],
      { stdio: ["ignore", "ignore", "ignore"] },
    );
    const sp = await browser.newPage({
      viewport: { width: 1280, height: 720 },
    });
    try {
      await waitForServer(`http://127.0.0.1:${slowPort}`, slow);
      await check("the next screen opens only once written and painted", sp, async () => {
        await sp.goto(`http://127.0.0.1:${slowPort}/`);
        await sp.click('[data-tab="new"]');
        await sp.fill("input[name=title]", "Slow");
        await sp.fill("input[name=new-passphrase]", PASS);
        await sp.fill("input[name=confirm]", PASS);
        await sp.click('button:has-text("Create story")');
        await sp.waitForSelector(".setup");
        await sp.click("button[name=start]");
        await sp.waitForSelector(".play");
        // Nothing made yet, on a phone held upright, the page loaded again from Setup: every
        // place is on the menu and opens, and leads to the game (2026-12-26 alpha).
        await sp.setViewportSize({ width: 390, height: 844 });
        await fromMenu(sp, "Setup");
        await sp.waitForSelector(".setup");
        await sp.reload();
        await sp.waitForSelector(".setup");
        for (const x of ["Edit", "Map", "Steer", "Being made", "Preferences", "Setup"]) {
          await fromMenu(sp, x);
          const name = x === "Steer" ? "Steer the story" : x;
          await sp.waitForSelector(`.place-bar h2:text-is("${name}")`);
          await sp.waitForSelector(".menu-sheet", { state: "detached" });
          if (x === "Edit") await sp.waitForSelector('[data-tab="screen"]');
          if (x === "Map") {
            const b = await sp.locator("label:has(input[name=map-all])").boundingBox();
            assert.ok(b && b.x >= 0 && b.x + b.width <= 390 && b.y > 0, "the switch is in view");
            if (shots) await sp.screenshot({ path: join(shots, "map-phone.png") });
          }
        }
        await fromMenu(sp, "Back to the story");
        await sp.waitForSelector(".play");
        await sp.setViewportSize({ width: 1280, height: 720 });
        // Every screen comes whole: never a beat over a blank or unpainted picture, and
        // at the end of a beat the way on stays shut (saying why) until the next screen
        // is written and painted.
        await sp.waitForFunction(
          () => document.querySelector(".play")?.getAttribute("data-beat"),
          null,
          { timeout: 60000 },
        );
        const shown = () =>
          sp.evaluate(() => {
            // (Whichever is there: the newest fades in over two frames.)
            const img = document.querySelector<HTMLImageElement>(".scene .layer");
            return !!img && (img.complete || img instanceof HTMLVideoElement);
          });
        let sawWait = false;
        const deadline = Date.now() + 240_000;
        // Beats moved through; the move lands after the click's request returns.
        let last: string | null = null;
        for (let screens = 0; screens < 6; ) {
          assert.ok(Date.now() < deadline, `stuck after ${screens} screens`);
          if (await sp.locator(".endcard").isVisible()) break;
          await sp.waitForFunction(() => !!document.querySelector(".scene .layer"), null, {
            timeout: 30_000,
          });
          assert.ok(await shown(), `screen ${screens} has its picture`);
          const beat = await sp.getAttribute(".play", "data-beat");
          if (last !== null && beat !== last) screens++;
          last = beat;
          if (await sp.locator(".choices").isVisible()) {
            const ready = sp.locator('.choice[data-state="ready"]');
            // A shut choice doesn't move the story (checked and clicked in one go, so
            // it can't turn ready in between).
            const shutExit = await sp.evaluate(() => {
              const b = document.querySelector<HTMLElement>('.choice[aria-disabled="true"]');
              b?.click();
              return b ? Number(b.dataset.exit) : null;
            });
            const clickedShut = shutExit !== null;
            // A choice's wait note ("painting…" and its ring) never covers its words, and
            // the list never covers the dialogue.
            const overlaps = await sp.evaluate(() => {
              const hit = (a: DOMRect, b: DOMRect) =>
                a.left < b.right && b.left < a.right && a.top < b.bottom && b.top < a.bottom;
              const bad: string[] = [];
              for (const c of document.querySelectorAll(".choice")) {
                const l = c.querySelector(".label")?.getBoundingClientRect();
                const n = c.querySelector(".wait-note")?.getBoundingClientRect();
                if (l && n && hit(l, n)) bad.push("note over a label");
              }
              const cs = document.querySelector(".choices")?.getBoundingClientRect();
              const d = document.querySelector(".dialog")?.getBoundingClientRect();
              if (cs && d && hit(cs, d)) bad.push("choices over the dialogue");
              return bad;
            });
            assert.deepEqual(overlaps, []);
            if (clickedShut) {
              sawWait = true;
              // Clicking a shut choice puts it first, but never moves on by itself: once
              // its screen is ready it takes another tap.
              // Marked first while it's made (or already ready, on a slow run: the mark
              // shows only while it isn't).
              const picked = shutExit;
              await sp
                .locator(
                  `.choice[data-exit="${picked}"].favored, .choice[data-exit="${picked}"][data-state="ready"]`,
                )
                .first()
                .waitFor({ timeout: 30_000 });
              const one = sp.locator(`.choice[data-exit="${picked}"][data-state="ready"]`);
              await one.waitFor({ timeout: 90000 });
              await sp.waitForTimeout(400);
              assert.equal(await sp.getAttribute(".play", "data-beat"), beat, "no auto-advance");
              await one.click();
            } else {
              await ready.first().waitFor({ timeout: 90000 });
              await ready.first().click();
            }
          } else {
            await sp.click(".play", { position: { x: 640, y: 200 } });
            const state = await sp.getAttribute(".play", "data-next");
            if (state && state !== "ready") {
              const atEnd = await sp.locator(".next-wait").isVisible();
              if (atEnd) {
                sawWait = true;
                // Asked for, it opens once ready (the tap is kept), and only whole: on a slow
                // run it may already have by now, so either still here, or there with its
                // picture painted.
                await sp.waitForTimeout(200);
                if ((await sp.getAttribute(".play", "data-beat")) === beat)
                  await sp.waitForFunction(
                    (b) => {
                      const p = document.querySelector(".play");
                      return (
                        p?.getAttribute("data-next") === "ready" ||
                        p?.getAttribute("data-beat") !== b
                      );
                    },
                    beat,
                    { timeout: 90000 },
                  );
                if ((await sp.getAttribute(".play", "data-beat")) !== beat) {
                  await sp.waitForFunction(() => !!document.querySelector(".scene .layer"), null, {
                    timeout: 30_000,
                  });
                  assert.ok(await shown(), "the next screen opened whole");
                }
              }
            }
          }
          // A fast reader: clicks on at once, so it meets screens still being made.
          await sp.waitForTimeout(150);
        }
        assert.ok(sawWait, "the next screen was waited on at least once");
      });

      // The same story with no generator connected (no GPU): it plays as far as it's
      // written, Play and Play & edit both work, and nothing that needs writing hangs.
      slow.kill();
      await new Promise((r) => setTimeout(r, 1000));
      const offPort = await freePort();
      const off = spawn(
        bin,
        ["--data", slowData, "--client", join(client, "dist"), "--bind", `127.0.0.1:${offPort}`],
        { stdio: ["ignore", "ignore", "ignore"] },
      );
      try {
        await waitForServer(`http://127.0.0.1:${offPort}`, off);
        await check("no generator: Start and Edit, as far as it's written", sp, async () => {
          const deadline = Date.now() + 120_000;
          await sp.goto(`http://127.0.0.1:${offPort}/`);
          await sp.fill("input[name=passphrase]", PASS);
          await sp.click(".title-screen form button[type=submit]");
          // The list is home, even for one story.
          await sp.click(".title-screen .story-pick");
          await sp.waitForSelector(".home-card .story-title");
          await sp.click('.menu-item:has-text("Start")');
          await sp.waitForSelector(".play .dialog");
          await sp.waitForSelector(".scene .layer.on", { timeout: 30_000 });
          // Read on to where the writing stopped: it ends (or its choices are shut with
          // the reason), never a wait for writing that can't happen.
          let ended = false;
          while (!ended) {
            assert.ok(Date.now() < deadline, "never reached the end of what's written");
            if (await sp.locator(".endcard").isVisible()) break;
            const open = sp.locator(".choices button.choice:not([disabled])");
            if (await sp.locator(".choices").isVisible()) {
              if ((await open.count()) === 0) {
                const title = await sp.getAttribute(".choices button.choice", "title");
                assert.ok(title?.includes("no generator"), `shut choice says why: ${title}`);
                ended = true;
                break;
              }
              await open.first().click();
            } else {
              await sp.click(".play", { position: { x: 640, y: 200 } });
              assert.equal(await sp.locator(".next-wait").count(), 0, "no wait for writing");
            }
            await sp.waitForTimeout(80);
          }
          // Edit: the tools are there; writing is refused, not hung.
          // ("/" is the story list: the story is picked from it.)
          await sp.goto(`http://127.0.0.1:${offPort}/`);
          await sp.click(".title-screen .story-pick");
          await sp.waitForSelector(".home-card .story-title");
          await fromMenu(sp, "Edit");
          await sp.waitForSelector(".edit-panel");
          const refused = await sp.evaluate(async () => {
            const h = sessionStorage.getItem("yarner.handle");
            const plays = await (await fetch(`/api/s/${h}/plays`)).json();
            const p = (plays.plays ?? plays)[0].id;
            const r = await fetch(`/api/s/${h}/plays/${p}/rerun`, {
              method: "POST",
              headers: { "content-type": "application/json" },
              body: "{}",
            });
            return [r.status, (await r.json()).error];
          });
          assert.equal(refused[0], 503, `rerun refused: ${refused}`);
        });

        await check("delete a story", sp, async () => {
          await sp.goto(`http://127.0.0.1:${offPort}/`);
          await sp.click(".title-screen .story-pick");
          await sp.waitForSelector(".home-card .story-title");
          await sp.click('.menu-item:has-text("Delete story")');
          // The wrong passphrase doesn't delete it.
          await sp.fill("input[name=delete-passphrase]", "not the passphrase");
          await sp.click('button:has-text("Delete for good")');
          await sp.waitForSelector('#toasts .toast:has-text("doesn\'t open this story")');
          await sp.fill("input[name=delete-passphrase]", PASS);
          await sp.click('button:has-text("Delete for good")');
          await sp.waitForSelector(".title-screen");
          // Gone: its passphrase opens nothing now.
          await sp.fill("input[name=passphrase]", PASS);
          await sp.click(".title-screen form button[type=submit]");
          await sp.waitForSelector('.title-screen :text("Nothing opens with that passphrase")');
        });

        await check("clear all stories (asks first, no passphrase)", sp, async () => {
          // One story to clear.
          await sp.click('[data-tab="new"]');
          await sp.fill("input[name=title]", "To clear");
          await sp.fill("input[name=new-passphrase]", "clear me please");
          await sp.fill("input[name=confirm]", "clear me please");
          await sp.click('button:has-text("Create story")');
          await sp.waitForSelector(".setup");
          await sp.evaluate(() => {
            sessionStorage.clear();
            location.hash = "#/";
          });
          await sp.reload();
          await sp.waitForSelector(".title-screen");
          // Saying no keeps it.
          sp.once("dialog", (d) => void d.dismiss());
          await sp.click("button.clear-all");
          await sp.fill("input[name=passphrase]", "clear me please");
          await sp.click(".title-screen form button[type=submit]");
          // The list is home, even for one story.
          await sp.click(".title-screen .story-pick");
          await sp.waitForSelector(".home-card .story-title");
          await sp.evaluate(() => {
            sessionStorage.clear();
            location.hash = "#/";
          });
          await sp.reload();
          await sp.waitForSelector(".title-screen");
          sp.once("dialog", (d) => void d.accept());
          // The page reloads once everything is gone (the title screen is already
          // showing, so waiting for it alone would race the clearing).
          await Promise.all([sp.waitForEvent("load"), sp.click("button.clear-all")]);
          await sp.waitForSelector(".title-screen");
          await sp.fill("input[name=passphrase]", "clear me please");
          await sp.click(".title-screen form button[type=submit]");
          await sp.waitForSelector('.title-screen :text("Nothing opens with that passphrase")');
        });
      } finally {
        off.kill();
      }
    } finally {
      await sp.close();
      slow.kill();
      rmSync(slowData, { recursive: true, force: true });
    }

    assert.deepEqual(errors, [], "no page errors");
    console.log(`\ne2e passed (${step} steps)`);
  } catch (e) {
    if (log) console.error(`\nserver log:\n${log.slice(-3000)}`);
    throw e;
  } finally {
    await browser.close();
    server.kill();
    await new Promise((r) => setTimeout(r, 300));
    rmSync(data, { recursive: true, force: true });
  }
}

main().catch((e: unknown) => {
  console.error(e);
  process.exit(1);
});
