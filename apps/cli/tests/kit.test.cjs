const test = require("node:test");
const assert = require("node:assert/strict");
const vm = require("node:vm");
const fs = require("node:fs");
const path = require("node:path");

function studio() {
  const elements = new Map();
  function $(id) {
    if (!elements.has(id))
      elements.set(id, {
        value: "",
        addEventListener(event, handler) { this[event] = handler; },
        getContext: () => ({ drawImage() {} }),
      });
    return elements.get(id);
  }
  const requests = [];
  const context = vm.createContext({
    $, Blob, atob, preview: { pause() {}, currentTime: 0.5 },
    revisions: [{ slug: "timeline-1", frames: 30 }],
    createImageBitmap: async () => ({ close() {}, width: 720, height: 1280 }),
    fetch: async (url, options) => {
      requests.push({ url, ...JSON.parse(options.body) });
      return Response.json({ approval: "checked", cover: "MA==", warnings: ["silent"], pl: 1, en: 0 });
    },
    Response,
  });
  const script = fs.readFileSync(path.join(__dirname, "../src/web/kit.js"), "utf8");
  const open = vm.runInContext(script + "\nkitScreen", context);
  open("timeline-1", "vertical");
  $("kitTitles").value = "Port\nCoast";
  $("kitDescription").value = "Widok";
  $("kitTags").value = "sea, coast";
  return { $, open, requests, context };
}

test("kit approval holds the exact reviewed frame and copy until an edit", async () => {
  const { $, requests, context } = studio();
  await $("kitCheck").onclick();
  assert.equal($("kitApproval").hidden, false);
  assert.match($("kitResult").textContent, /bez dźwięku/);
  context.preview.currentTime = 0.8;
  await $("kitDownload").onclick();
  assert.deepEqual(requests[1], {
    url: "/api/kits/timeline-1", landscape: false, frame: 15,
    copy: { titles: ["Port", "Coast"], description: "Widok", tags: ["sea", "coast"] },
    approval: "checked",
  });
  $("kitFields").oninput();
  await $("kitDownload").onclick();
  assert.equal(requests.length, 2);
  assert.equal($("kitApproval").hidden, true);
});

test("busy renders and connection failures have different remedies", async () => {
  const { $, context } = studio();
  context.fetch = async () => new Response(null, { status: 429 });
  await $("kitCheck").onclick();
  assert.match($("kitResult").textContent, /zajęte/);
  assert.doesNotMatch($("kitResult").textContent, /połączenie/);
  context.fetch = async () => { throw new TypeError("fetch failed"); };
  await $("kitCheck").onclick();
  assert.match($("kitResult").textContent, /połączenie/);
  assert.equal($("kitApproval").hidden, true);
});

test("late replies cannot move approval or copy to another render", async () => {
  const { $, open } = studio();
  const response = $("kitCheck").onclick();
  open("timeline-2", "landscape");
  await response;
  assert.equal($("kitApproval").hidden, true);
  assert.equal($("kitDescription").value, "");
  assert.equal($("kitResult").textContent, "");
  assert.match($("kitHint").textContent, /16:9/);
});
