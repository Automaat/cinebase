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
