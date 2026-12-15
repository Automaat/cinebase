const test = require("node:test");
const assert = require("node:assert/strict");
const vm = require("node:vm");
const fs = require("node:fs");
const path = require("node:path");

const script = fs.readFileSync(path.join(__dirname, "../src/web/voice.js"), "utf8");

function studio(secure, getUserMedia) {
  const elements = {};
  const $ = (id) => elements[id] ??= {
    open: true, addEventListener(name, fn) { this[name] = fn; },
    add() {}, replaceChildren() {}, reportValidity() { return true; },
  };
  const uploads = [];
  const preview = Object.assign(new EventTarget(), {
    currentTime: 1.25, pause() {}, muted: false, play: async () => {},
  });
  const context = {
    $, musicJob: null, preview, Blob, setTimeout, clearTimeout,
    navigator: { mediaDevices: { getUserMedia } },
    Option: class {},
    window: { isSecureContext: secure, MediaRecorder: true, addEventListener() {} },
    MediaRecorder: class {
      start() { preview.started = true; this.state = "recording"; }
      stop() {
        this.state = "inactive";
        this.ondataavailable({ data: new Blob(["simulated"]) });
        setImmediate(() => this.onstop());
      }
    },
    OfflineAudioContext: class {
      async decodeAudioData() {
        return { numberOfChannels: 1, duration: 1, length: 48000,
          getChannelData: () => new Float32Array(48000).fill(0.5) };
      }
    },
    async fetch(url, request) {
      uploads.push({ url, request });
      return { ok: true, json: async () => ({ id: "take", frames: 30, at_frame: 38 }) };
    },
  };
  const desk = vm.runInNewContext(script + "\nnarration", context);
  desk.load({ source: "demo", frames: 60, takes: [], sound: {} });
  return { $, desk, uploads, preview, context };
}

test("HTTP import uses the playhead, mono PCM and the remaining picture duration", async () => {
  const { $, desk, uploads } = studio(false);
  assert.equal($("voiceRecord").disabled, true);
  assert.equal($("voiceFile").disabled, false);
  $("voiceFile").files = [new Blob(["input"])];
  await $("voiceFile").onchange();
  const [{url, request}] = uploads;
  assert.equal(url, "/api/voice/demo?at_frame=38");
  assert.equal(request.headers["X-Cinebase"], "1");
  const audio = Buffer.from(request.body);
  assert.equal(audio.toString("ascii", 0, 4), "RIFF");
  assert.equal(audio.readUInt32LE(24), 48000);
  assert.equal(audio.readInt16LE(44), 16384);
  assert.equal(audio.length, 96044);
  assert.equal(desk.edit().frames, 22);
  assert.equal(desk.edit().at_frame, 38);
  $("voiceStart").value = 12;
  $("voiceStart").oninput();
  assert.equal(desk.edit().frames, 18);
  $("voiceTake").value = "";
  $("voiceTake").onchange();
  assert.equal(desk.edit(), null);
});

test("denied microphone leaves import usable and keeps the selected take", async () => {
  const { $, desk, uploads } = studio(true, async () => {
    throw new DOMException("denied", "NotAllowedError");
  });
  const voice = { source: "demo", take: "old", frames: 7, start_frame: 2, at_frame: 3, gain_db: -4 };
  desk.load({ source: "demo", frames: 60, takes: [{id:"old",frames:12}], sound: { voice } });
  await $("voiceRetake").onclick();
  await new Promise(setImmediate);
  assert.match($("voiceStatus").textContent, /Brak dostępu/);
  assert.equal($("voiceFile").disabled, false);
  assert.equal(desk.busy(), false);
  assert.deepEqual({ ...desk.edit() }, voice);
  assert.equal(uploads.length, 0);
});

test("stop releases the microphone and restores sound before saving", async () => {
  let stopped = 0;
  const { $, preview, uploads } = studio(true, async () => ({
    getTracks: () => [{ stop() { stopped++; } }],
  }));
  await $("voiceRecord").onclick();
  assert.equal(preview.muted, true);
  $("voiceRecord").onclick();
  assert.equal(stopped, 1);
  assert.equal(preview.muted, false);
  await new Promise(setImmediate);
  assert.equal(uploads.length, 1);
});

test("late permission after leaving review stops the stream without recording", async () => {
  let grant, stopped = false;
  const { $, desk, uploads } = studio(true, () => new Promise(resolve => grant = resolve));
  const pending = $("voiceRecord").onclick();
  desk.reset();
  grant({ getTracks: () => [{ stop() { stopped = true; } }] });
  await pending;
  assert.equal(stopped, true);
  assert.equal(uploads.length, 0);
});

test("switching cuts saves the take against the old cut without changing the new desk", async () => {
  const { $, desk, uploads } = studio(true, async () => ({ getTracks: () => [] }));
  await $("voiceRecord").onclick();
  desk.reset();
  desk.load({ source: "other", frames: 60, takes: [], sound: {} });
  await new Promise(setImmediate);
  assert.equal(uploads.length, 1);
  assert.equal(uploads[0].url, "/api/voice/demo?at_frame=38");
  assert.equal(desk.edit(), null);
  assert.equal($("voiceStatus").textContent, "");
});

test("a completed mix cannot interrupt a new recording", async () => {
  const { $, desk, context, uploads } = studio(true, async () => ({ getTracks: () => [] }));
  const music = fs.readFileSync(path.join(__dirname, "../src/web/music.js"), "utf8");
  $("revision").value = "demo";
  $("scoreTrack").options = [];
  $("soundDesk").open = false;
  let finish;
  const job = new Promise(resolve => finish = resolve);
  Object.assign(context, {
    state: { items: [] }, narration: desk,
    api: async (route) => route === "music" ? job : [{ slug: "music-test" }],
  });
  vm.runInNewContext(music + '\nsoundSlug = "demo";', context);
  let switches = 0;
  context.switchCut = () => switches++;
  const mix = context.makeMix({});
  await $("voiceRecord").onclick();
  finish({ id: "music-test", status: "ready" });
  await mix;
  assert.equal(switches, 0);
  assert.equal(desk.busy(), true);
  $("voiceRecord").onclick();
  await new Promise(setImmediate);
  assert.equal(uploads.length, 1);
});

test("graphics completion leaves the recorder and review playhead alone", async () => {
  const { $, desk, context, uploads, preview } = studio(true, async () => ({ getTracks: () => [] }));
  $("revision").value = "demo";
  $("artTitle").value = "Title";
  $("artKicker").value = "";
  $("artLab").close = () => {};
  let finish, switches = 0;
  const job = new Promise(resolve => finish = resolve);
  Object.assign(context, {
    narration: desk, musicCuts: [], api: () => job,
    waitForEdit: async () => [{ slug: "graphics-test" }],
    switchCut: () => switches++,
  });
  vm.runInNewContext(fs.readFileSync(path.join(__dirname, "../src/web/graphics.js"), "utf8"), context);
  const render = $("artForm").onsubmit({ preventDefault() {} });
  await $("voiceRecord").onclick();
  const position = preview.currentTime;
  finish({ id: "graphics-test" });
  await render;
  assert.match($("artStatus").textContent, /Gotowe/);
  assert.equal(switches, 0);
  assert.equal(preview.currentTime, position);
  assert.equal(desk.busy(), true);
  $("voiceRecord").onclick();
  await new Promise(setImmediate);
  assert.equal(uploads.length, 1);
});

test("picture interruptions finish the take at the original position", async () => {
  for (const event of ["seeking", "pause", "emptied", "waiting", "ended"]) {
    let stops = 0;
    const { $, preview, desk, uploads } = studio(true, async () => ({
      getTracks: () => [{ stop() { stops++; } }],
    }));
    await $("voiceRecord").onclick();
    preview.currentTime = 0;
    preview.dispatchEvent(new Event(event));
    preview.dispatchEvent(new Event("pause"));
    await new Promise(setImmediate);
    assert.equal(stops, 1);
    assert.equal(desk.busy(), false);
    assert.equal(uploads.length, 1);
    assert.equal(uploads[0].url, "/api/voice/demo?at_frame=38");
  }
});

test("recording waits for playback and a cancelled start releases the microphone", async () => {
  for (const cancel of [false, true]) {
    let begin, stopped = 0;
    const { $, desk, preview, uploads } = studio(true, async () => ({
      getTracks: () => [{ stop() { stopped++; } }],
    }));
    preview.play = () => new Promise(resolve => begin = resolve);
    const ready = $("voiceRecord").onclick();
    await new Promise(setImmediate);
    assert.ok(!preview.started);
    if (cancel) desk.reset();
    begin();
    await ready;
    assert.equal(!!preview.started, !cancel);
    if (!cancel) $("voiceRecord").onclick();
    await new Promise(setImmediate);
    assert.equal(stopped, 1);
    assert.equal(preview.muted, false);
    assert.equal(uploads.length, cancel ? 0 : 1);
  }
});
