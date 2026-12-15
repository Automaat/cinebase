const assert = require("node:assert/strict");
const { readFileSync } = require("node:fs");
const { join } = require("node:path");
const test = require("node:test");
const vm = require("node:vm");

const script = readFileSync(
  join(__dirname, "../src/web/timeline-review.js"),
  "utf8",
);
const { instructionPatch } = vm.runInNewContext(
  script + "\n({instructionPatch})",
  { structuredClone },
);
const event = (at_frame, frames, start_ms = 0) => ({
  at_frame,
  frames,
  start_ms,
  asset: 1,
});

test("the last note seek wins over a pending pause and step on both players", () => {
  const seek = vm.runInNewContext(script + "\nseekReviewFrame");
  const players = [0, 1].map(() => ({
    seeking: false,
    frame: 20,
    get currentTime() {
      return this.frame / 30;
    },
    set currentTime(time) {
      assert.equal(this.seeking, false);
      this.seeking = true;
      this.next = Math.round(time * 30);
    },
    settle() {
      this.frame = this.next;
      this.seeking = false;
      this.onseeked?.();
    },
  }));
  for (const video of players) seek(video, 21 / 30);
  players[0].settle();
  for (const video of players) {
    seek(video, 22 / 30);
    seek(video, 23 / 30);
    video.settle();
    assert.equal(video.next, 23);
    video.settle();
    assert.equal(video.frame, 23);
    assert.equal(video.onseeked, null);
  }
});

test("note submissions target the original snapshot and clear only the submitted draft", async () => {
  const element = () => ({
    children: [],
    setAttribute() {},
    append(...nodes) {
      this.children.push(...nodes);
    },
    replaceChildren() {
      this.children = [];
    },
  });
  let resolve, reject, request;
  const context = {
    element,
    action: (_, click) => ({ click }),
    toast() {},
    api: (path, body) => {
      request = { path, ...body };
      return new Promise((ok, fail) => {
        resolve = ok;
        reject = fail;
      });
    },
  };
  const reviewNotes = vm.runInNewContext(script + "\nreviewNotes", context);
  const drafts = { notes: new Map(), sending: new Set() };
  const open = () => reviewNotes("projects/7/timeline", drafts, () => {});
  const initial = open();
  for (const version of [9, 10]) {
    const box = element();
    initial.attach(
      box,
      version,
      [],
      () => {},
      () => {},
      () => 23,
    );
    const input = box.children[0].children[1];
    input.value = "draft " + version;
    input.oninput();
  }
  initial.detach();
  let reopened = open();
  const pending = () => reopened.pending.children[0].children;
  assert.equal(pending()[1].value, "draft 9");
  let attempt = pending()[2].click();
  assert.deepEqual(request, {
    path: "projects/7/timeline/9/notes",
    frame: 23,
    text: "draft 9",
  });
  reject(new Error("offline"));
  await attempt;
  assert.equal(pending()[1].value, "draft 9");
  attempt = pending()[2].click();
  reopened = open();
  const newer = pending()[1];
  newer.value = "changed while submitting";
  newer.oninput();
  resolve([[23, "draft 9"]]);
  await attempt;
  assert.equal(pending()[1].value, "changed while submitting");
  attempt = pending()[2].click();
  resolve([[23, "changed while submitting"]]);
  await attempt;
  assert.equal(reopened.pending.children.length, 1);
  assert.equal(pending()[1].value, "draft 10");
});

test("retimed trims move narration on playback and camera audio on source time", () => {
  const plan = {
    shots: [
      {
        frames: 40,
        speed: [
          { source: 20, output: 10 },
          { source: 20, output: 60 },
        ],
      },
      { frames: 30 },
    ],
    audio: [event(0, 40), event(40, 30)],
    sound: { voice: { at_frame: 70, frames: 10 } },
  };
  const cut = (frames) =>
    structuredClone(
      instructionPatch(
        "Skróć ujęcie 1 o " + frames + " kl",
        { plan },
        2,
        "demo",
      ).change.plan,
    );
  const result = cut(30);
  assert.equal(result.shots[0].frames, 30);
  assert.deepEqual(result.shots[0].speed, [
    { source: 20, output: 10 },
    { source: 10, output: 30 },
  ]);
  assert.deepEqual(result.audio, [event(0, 30), event(30, 30)]);
  assert.equal(result.sound.voice.at_frame, 40);
  assert.deepEqual(cut(65).shots[0].speed, [{ source: 10, output: 5 }]);
  assert.deepEqual(cut(1).audio, plan.audio);
  assert.throws(() => cut(70), /klatkę/);
});

test("trim shifts later narration and rejects a cut through a take", () => {
  const cut = (at_frame) =>
    instructionPatch(
      "Skróć ujęcie 1 o 3 kl",
      {
        plan: {
          shots: [{ frames: 30 }, { frames: 30 }],
          audio: [],
          sound: { voice: { at_frame, frames: 10 } },
        },
      },
      2,
      "demo",
    );
  assert.equal(cut(30).change.plan.sound.voice.at_frame, 27);
  assert.throws(() => cut(25), /narrację/);
});

test("trim preserves the retained part of camera motion", () => {
  const cut = (shot, frames) =>
    instructionPatch(
      "Skróć ujęcie 1 o " + frames + " kl",
      { plan: { shots: [shot], audio: [] } },
      2,
      "demo",
    ).change.plan.shots[0];
  const shot = {
    frames: 91,
    focus_x: 0.1,
    pan: [0.5, 0.8],
    finish: { curve: [0.2, 0.3, 0.6, 0.9] },
  };
  const result = cut(shot, 45);
  assert.equal(result.frames, 46);
  assert.equal(result.pan.at(-1), 0.5);
  assert(Math.abs(result.finish.curve.at(-1) - 0.45) < 1e-6);
  assert.equal(result.finish.curve[0], 0.2);
  assert(result.pan.length <= 32 && result.finish.curve.length <= 33);
  assert.equal(cut(shot, 90).pan.at(-1), 0.1);
  assert.equal(cut({ frames: 91, zoom_to: 1.4 }, 45).zoom_to, 1.2);
});
function trim(audio, command, layers = []) {
  const plan = {
    shots: [{ frames: 30 }, { frames: 30 }],
    audio,
    sound: { layers },
  };
  const original = structuredClone(plan);
  const patch = instructionPatch(command, { plan }, 2, "demo");
  assert.deepEqual(plan, original);
  return structuredClone(patch.change.plan);
}

test("trim a shot with end-aligned camera audio", () => {
  const audio = [event(0, 30), event(30, 30, 1000)];
  assert.deepEqual(trim(audio, "Skróć ujęcie 1 o 3 kl").audio, [
    event(0, 27),
    event(27, 30, 1000),
  ]);
  assert.deepEqual(trim(audio, "Skróć ujęcie 2 o 3 kl").audio, [
    event(0, 30),
    event(30, 27, 1000),
  ]);
  assert.throws(() => trim(audio, "Skróć ujęcie 1 o 1 s"), /klatkę/);
});

test("split a spanning recording and shift sound layers at the cut", () => {
  const result = trim(
    [event(15, 45, 200), event(28, 2), event(29, 4)],
    "Skróć ujęcie 1 o 3 kl",
    [
      { at_frame: 0, frames: 60 },
      { at_frame: 27, frames: 3 },
      { at_frame: 32, frames: 15 },
    ],
  );
  assert.deepEqual(result.audio, [
    event(15, 12, 200),
    event(27, 30, 700),
    event(27, 3, 33),
  ]);
  assert.deepEqual(result.sound.layers, [
    { at_frame: 0, frames: 57 },
    { at_frame: 29, frames: 15 },
  ]);
});
