const test = require("node:test");
const assert = require("node:assert/strict");
const vm = require("node:vm");
const path = require("node:path");
const fs = require("node:fs");
const code = fs.readFileSync(path.join(__dirname, "../src/web/elevenlabs.js"), "utf8");

function setup(status = {}) {
  const elements = {}, calls = [], variants = [];
  const $ = id => elements[id] ??= {
    addEventListener() {}, removeAttribute() {}, pause() {}, options: [],
    add(option) { this.options.push(option); },
    replaceChildren(...options) { this.options = options; },
  };
  const window = {};
  const context = {
    $, window, preview: $("preview"), soundSlug: "demo", musicJob: null,
    Option: class { constructor(text, value) { Object.assign(this, { text, value }); } },
    narration: { busy: () => false }, setEffectTime() { $("soundHere").clicked = true; },
    async api(route, body) {
      calls.push({ route, body });
      if (!body) return { enabled: true, variants, remaining: 5, daily_limit: 10, ...status };
      if (route === "elevenlabs/prepare") return variants[0] ?? { ...body, id: "abcdef", state: "confirmation_required" };
      const item = { ...body.spec, id: body.id, state: "cached", file: "eleven-abcdef.wav" };
      variants.push(item);
      return item;
    },
  };
  $("elevenKind").value = "music";
  $("elevenVariant").value = "1";
  $("revision").value = "demo";
  vm.runInNewContext(code, context);
  window.generatedAudio.load(181);
  const prepare = () => $("elevenForm").onsubmit({ preventDefault() {} });
  return { $, calls, prepare, desk: window.generatedAudio };
}

test("missing FFmpeg disables purchases while cached audio remains available", async () => {
  const { $, calls } = setup({ enabled: false, reason: "missing_ffmpeg",
    variants: [{ kind: "music", id: "abcdef", duration_ms: 3000, variant: 1, state: "cached" }] });
  await $("elevenReload").onclick();
  assert.match($("elevenStatus").textContent, /FFmpeg/);
  assert.equal($("elevenForm").hidden, true);
  assert.equal($("elevenLibrary").hidden, false);
  assert.deepEqual(calls.map(c => c.route), ["elevenlabs"]);
});

test("no paid call on a preset, edit, duplicate confirmation, cache hit or reload", async () => {
  const { $, calls, prepare } = setup();
  assert.equal($("elevenSeconds").value, 6.033);
  $("elevenExample").onclick();
  assert.equal(calls.length, 0);
  await prepare();
  $("elevenPrompt").value = "Rain";
  $("elevenForm").oninput();
  await $("elevenPay").onclick();
  assert.equal(calls.length, 1);
  await prepare();
  await Promise.all([$("elevenPay").onclick(), $("elevenPay").onclick()]);
  await prepare();
  await $("elevenReload").onclick();
  const paid = calls.filter(c => c.route === "elevenlabs/generate");
  assert.equal(paid.length, 1);
  assert.deepEqual(JSON.parse(JSON.stringify(paid[0].body)), {
    id: "abcdef", confirm_cost: true,
    spec: { kind: "music", duration_ms: 6033, prompt: "Rain", variant: 1 },
  });
});

test("choosing an effect sets the existing mixer playhead without saving or publishing", async () => {
  const { $, calls, prepare, desk } = setup();
  $("elevenKind").value = "effect";
  $("elevenKind").onchange();
  $("elevenPrompt").value = "A single splash";
  await prepare();
  await $("elevenPay").onclick();
  const count = calls.length;
  assert.equal($("elevenPlayer").src, "/api/elevenlabs/audio/abcdef");
  $("elevenUse").onclick();
  assert.equal($("soundEffect").value, "eleven-abcdef.wav");
  assert.ok($("soundHere").clicked);
  assert.equal(desk.track(), "");
  assert.equal(calls.length, count);
});
