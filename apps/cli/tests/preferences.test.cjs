const assert = require("node:assert/strict");
const { readFileSync } = require("node:fs");
const { join } = require("node:path");
const test = require("node:test");
const vm = require("node:vm");

const script = ["timeline-review", "preferences"]
  .map((file) => readFileSync(join(__dirname, "../src/web", file + ".js"), "utf8"))
  .join("\n");
const { editorialProfile, editorialChange, editorialRank, editorialShots, editorialProposal } =
  vm.runInNewContext(
    script +
      "\n({ editorialProfile, editorialChange, editorialRank, editorialShots, editorialProposal })",
  );

const vote = {
  version: 3,
  index: 0,
  role: "first",
  kind: "reel",
  category: "pace",
  choice: "short",
  accepted: true,
};

test("cold start, pausing and removing a project guard writes and recommendations", () => {
  const profile = editorialProfile();
  const write = (op, id = 1) => editorialChange(profile, id, op, vote);
  assert.equal(write("rate"), false);
  assert.equal(profile.revision, 0);
  write("include");
  assert.equal(editorialRank(profile, 1, vote).length, 0);
  write("rate");
  assert.equal(write("rate", 2), false);
  assert.equal(editorialRank(profile, 2, vote).length, 0);
  write("include", 2);
  assert.equal(editorialRank(profile, 2, vote)[0].score, 3);
  write("pause");
  assert.equal(write("include", 3), false);
  assert.equal(write("rate", 2), false);
  assert.equal(editorialRank(profile, 2, vote).length, 0);
  write("resume");
  assert.equal(editorialRank(profile, 2, vote)[0].yes, 1);
  write("exclude");
  assert.equal(editorialRank(profile, 2, vote).length, 0);
  assert.equal(write("rate"), false);
  write("include");
  assert.equal(profile.projects[1].length, 0);
  write("rate");
  write("reset");
  assert.equal(profile.enabled, false);
  assert.deepEqual(Object.keys(profile.projects), []);
});

test("only explicit, minimal decisions for all six categories survive serialization", () => {
  const profile = editorialProfile();
  editorialChange(profile, 1, "include");
  for (const [category, choice] of Object.entries({
    shot: "angle",
    pace: "short",
    transition: "fade",
    type: "large",
    music: "beat",
    agent: "text",
  })) {
    const input = {
      ...vote,
      category,
      choice,
      note: "PRIVATE",
      path: "PRIVATE",
      gps: "PRIVATE",
      title: "PRIVATE",
    };
    editorialChange(profile, 1, "rate", input);
    assert.equal(editorialChange(profile, 1, "rate", input), false);
    assert.equal(editorialRank(profile, 1, input)[0].yes, 1);
    editorialChange(profile, 1, "rate", { ...input, accepted: false });
    const [result] = editorialRank(profile, 1, input);
    assert.equal(result.score, -3);
    assert.equal(result.example, undefined);
    assert.equal(result.yes, 0);
    editorialChange(profile, 1, "undo");
    assert.equal(editorialRank(profile, 1, input)[0].score, 3);
  }
  assert.equal(profile.projects[1].length, 6);
  assert.doesNotMatch(JSON.stringify(profile), /PRIVATE/);
});

test("format and position change the leader and example, negative evidence demotes it", () => {
  const profile = editorialProfile();
  for (const id of [1, 2, 3]) editorialChange(profile, id, "include");
  const other = { ...vote, kind: "vlog", role: "last", choice: "long" };
  editorialChange(profile, 1, "rate", other);
  editorialChange(profile, 2, "rate", vote);
  editorialChange(profile, 3, "rate", { ...other, choice: "short" });
  const [top] = editorialRank(profile, 3, vote);
  assert.equal(top.score, 4);
  assert.match(top.example, /^#2 /);
  assert.equal(top.format, 1);
  assert.equal(top.position, 1);
  editorialChange(profile, 2, "rate", { ...vote, version: 4, accepted: false });
  assert.equal(editorialRank(profile, 3, vote)[0].choice, "long");
  editorialChange(profile, 2, "undo");
  editorialChange(profile, 3, "exclude");
  assert.equal(editorialRank(profile, 1, other)[0].choice, "long");
  assert.equal(editorialRank(profile, 1, vote)[0].choice, "short");
});

test("uses review playback frames, collection switches, slides and agent diffs", () => {
  const doc = {
    plan: {
      shots: [
        { asset: 1, frames: 180, speed: [{ output: 22 }, { output: 32 }] },
        { asset: 2, frames: 90, fade_out: true },
        { asset: 3, frames: 180, reveal: {} },
      ],
    },
  };
  const shots = editorialShots(doc, [
    { id: 1, kind: "video", collection: "PRIVATE-A" },
    { id: 2, kind: "video", collection: "PRIVATE-B" },
    { id: 3, kind: "photo" },
  ]);
  assert.equal(shots[0].pace, "short");
  assert.equal(shots[1].start, 54);
  assert.equal(shots[1].shot, "angle");
  assert.equal(shots[1].transition, "fade");
  assert.equal(shots[2].shot, "reveal");
  assert.equal(shots[2].role, "last");
  assert.doesNotMatch(JSON.stringify(shots), /PRIVATE/);
  assert.equal(editorialShots({ editor: { slides: [{ asset: 3 }] } }, [])[0].shot, "photo");
  const next = structuredClone(doc);
  next.plan.shots[1].frames = 75;
  assert.equal(editorialProposal(doc, next).choice, "trim");
  next.plan.shots[1].title = "PRIVATE";
  const proposal = editorialProposal(doc, next);
  assert.equal(proposal.index, 1);
  assert.equal(proposal.choice, "text");
  assert.doesNotMatch(JSON.stringify(proposal), /PRIVATE/);
});

test("appended shots rate the picture at the last saved position", () => {
  const shots = [
    { asset: 1, frames: 40 },
    { asset: 2, frames: 30 },
  ];
  const base = { plan: { shots } };
  const next = { plan: { shots: [...shots, { asset: 3, frames: 20 }] } };
  const proposal = editorialProposal(base, next);
  assert.equal(proposal.index, 1);
  assert.equal(proposal.choice, "picture");
  assert.equal(editorialShots(base, [])[proposal.index].role, "last");
  const audio = { plan: { shots, audio: [{ gain_db: 1 }] } };
  assert.equal(editorialProposal(base, audio).choice, "audio");
});

test("untimed slides offer neither pacing nor transitions", () => {
  const categories = vm.runInNewContext(script + "\neditorialCategories");
  const album = categories({ editor: { slides: [{ asset: 1 }] } });
  assert.equal(album.pace, undefined);
  assert.equal(album.transition, undefined);
  assert.ok(album.shot);
  assert.ok(categories({ plan: { shots: [] } }).transition);
});

test("a stale tab cannot overwrite another tab's exclusion", async () => {
  let saved;
  const indexedDB = {
    open() {
      const request = {
        result: {
          close() {},
          transaction() {
            const tx = {
              objectStore: () => ({
                get() {
                  const read = { result: structuredClone(saved) };
                  queueMicrotask(() => {
                    read.onsuccess();
                    tx.oncomplete();
                  });
                  return read;
                },
                put(profile) {
                  saved = structuredClone(profile);
                },
              }),
            };
            return tx;
          },
        },
      };
      queueMicrotask(() => request.onsuccess());
      return request;
    },
  };
  const store = vm.runInNewContext(script + "\neditorialStore", { indexedDB });
  const key = "a".repeat(32);
  const { profile } = await store(key, { operation: "include", id: 1, revision: 0 });
  const tab = { id: 1, revision: profile.revision };
  assert.ok((await store(key, { ...tab, operation: "exclude" })).changed);
  const stale = await store(key, { ...tab, operation: "rate", vote });
  assert.ok(stale.conflict);
  assert.equal(stale.changed, false);
  assert.equal((await store(key)).profile.projects[1], undefined);
  assert.equal(saved.revision, 2);
});

test("a broadcast before or after a conflicting vote keeps the retry warning", async () => {
  const element = (tag, textContent) => ({
    tag,
    textContent,
    children: [],
    append(...nodes) {
      this.children.push(...nodes);
    },
    replaceChildren(...nodes) {
      this.children = nodes;
    },
    setAttribute() {},
    add() {},
  });
  let channel;
  const scope = vm.createContext({
    element,
    state: { items: [] },
    action: (label, onclick) => ({ textContent: label, onclick }),
    Option: class {},
    BroadcastChannel: class {
      constructor() {
        channel = this;
      }
      postMessage() {}
      close() {}
    },
  });
  const mount = vm.runInContext(script + "\neditorialPreferences", scope);
  const profile = editorialProfile();
  editorialChange(profile, 1, "include");
  let finishWrite;
  scope.editorialStore = (_, change) =>
    change
      ? new Promise((resolve) => {
          finishWrite = resolve;
        })
      : Promise.resolve({ profile });
  const root = element("section");
  const controls = mount(
    root,
    { id: 1, kind: "reel" },
    {
      draft: { version: 3, plan: { shots: [{ asset: 1, frames: 40 }] } },
    },
  );
  controls.update();
  const [panel] = root.children;
  const [, status, body] = panel.children;
  const accept = () =>
    body.children
      .flatMap((node) => node.children ?? [])
      .find((node) => node.textContent === "Akceptuję")
      .onclick();
  const settle = () => new Promise((resolve) => setImmediate(resolve));
  panel.open = true;
  panel.ontoggle();
  await settle();
  const attempt = accept();
  channel.onmessage();
  finishWrite({ profile, conflict: true });
  await attempt;
  await settle();
  assert.match(status.textContent, /Sprawdź i ponów/);
  channel.onmessage();
  await settle();
  assert.match(status.textContent, /Sprawdź i ponów/);
  const retry = accept();
  finishWrite({ profile, changed: true });
  await retry;
  assert.match(status.textContent, /Zapisano/);
  controls.close();
});
