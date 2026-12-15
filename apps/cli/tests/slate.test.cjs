const test = require("node:test");
const assert = require("node:assert/strict");
const vm = require("node:vm");
const fs = require("node:fs");
const path = require("node:path");

const script = fs.readFileSync(path.join(__dirname, "../src/web/projects.js"), "utf8");

function studio() {
  const elements = {};
  function element(tag, textContent) {
    return {
      tag, textContent, children: [],
      append(...nodes) { this.children.push(...nodes); },
      prepend(node) { this.children.unshift(node); },
      replaceChildren() { this.children = []; },
    };
  }
  const $ = id => elements[id] ??= element(id);
  const state = { projects: true, trip: { id: 1 }, items: [{ id: 3, duration: 3000 }] };
  const writes = [];
  const context = {
    $, state, element, inTrip: () => true, tripImage: () => element("img"),
    action: (text, onclick) => Object.assign(element("button", text), { onclick }),
    entry: (item, hit) => ({ item, hit }), openItem: () => {}, visible: [], toast: () => {},
    async api(url, data) {
      if (data) return writes.push([url, data]);
      return {
        revision: "abc", recent: [],
        stories: [{
          title: "Test", hook: "Start", format: "cinematic", gaps: { 3: ["quote"] },
          beats: [{ event: 3, camera: 1, asset: 3, start_ms: 500, frames: 30 }],
        }],
      };
    },
  };
  vm.runInNewContext(script, context);
  $("slate").open = true;
  return { $, context, writes };
}

test("browsing a range stays read-only until approval", async () => {
  const { $, context, writes } = studio();
  await context.loadSlate();
  const card = $("slateGrid").children[0];
  const [preview, approve] = card.children.filter(n => n.tag === "button");
  preview.onclick();
  assert.equal(context.visible[0].hit.start_ms, 500);
  assert.equal(context.visible[0].hit.end_ms, 1500);
  assert.equal(writes.length, 0);
  await approve.onclick();
  assert.deepEqual(JSON.parse(JSON.stringify(writes)), [
    ["slate/1", { revision: "abc", format: "cinematic", approve: true }],
  ]);
  assert.equal($("slate").open, false);
});

test("the plan finishes loading while Events is visible without moving focus", async () => {
  const { $, context, writes } = studio();
  const response = context.loadSlate("cinematic");
  context.state.projects = false;
  await response;
  context.state.projects = true;
  assert.match($("slateStatus").textContent, /Wybierz historię/);
  assert.equal($("slateGrid").children.length, 1);
  assert.equal($("slateGrid").children[0].open, true);
  assert.equal(writes.length, 0);
});

test("a trip switch discards the old response and approval", async () => {
  const { $, context, writes } = studio();
  await context.loadSlate();
  const old = $("slateGrid").children[0].children.at(-1);
  const response = context.loadSlate();
  context.state.trip.id = 2;
  await response;
  await old.onclick();
  assert.equal($("slateGrid").children.length, 0);
  assert.equal(writes.length, 0);
});

test("returning to the original trip does not revive an invalidated response", async () => {
  const { $, context } = studio();
  const response = context.loadSlate();
  context.state.trip.id = 2;
  context.resetSlate();
  context.state.trip.id = 1;
  await response;
  assert.equal($("slate").open, false);
  assert.equal($("slateGrid").children.length, 0);
});
