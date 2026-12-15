const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const test = require("node:test");
const vm = require("node:vm");

const script = fs.readFileSync(path.join(__dirname, "../src/web/publications.js"), "utf8");
const { referenceAnalysis, publicationSummary } = vm.runInNewContext(
  script + "\n({ referenceAnalysis, publicationSummary })",
);
const ref = { id: 1, opening: "speech", seconds: [4, 6, 2] };
const post = (reference, retention, saves = null) => ({
  published: true,
  reference,
  metrics: { retention, saves, shares: null },
});
const take = { asset: 3, start: 1300, end: 3500, speech: true, jpeg: false };

test("sparse evidence keeps unknowns separate from zeros and retains the observed rhythm", () => {
  const posts = [post(1, 0), post(1, null, 0), post(2, 80), { ...post(1, 99), published: false }];
  const result = referenceAnalysis(ref, posts, [take]);
  assert.equal(result.total, 12);
  assert.equal(result.following, 4);
  assert.equal(result.duration, 4);
  assert.equal(result.match, undefined);
  assert.equal(result.measures[0].own.n, 1);
  assert.equal(result.measures[0].own.value, 0);
  assert.equal(result.measures[1].own.n, 1);
  assert.equal(result.measures[2].own, null);
  assert.match(publicationSummary(result.measures)[0], /0% \(n=1\) \/ 80% \(n=1\)/);
});

test("compare published retention and match the requested kind and available range offline", () => {
  const posts = [post(1, 10), post(1, 30), post(2, 80), post(2, 90)];
  const photo = { asset: 4, jpeg: true, accepted: true };
  const scene = { ...take, asset: 6, speech: false };
  const choices = [photo, scene, take, { ...take, asset: 9, accepted: true }];
  const result = referenceAnalysis(ref, posts, choices);
  assert.equal(result.duration, 2);
  assert.equal(result.match.asset, 9);
  assert.equal(referenceAnalysis({ ...ref, opening: "photo" }, posts, choices).match, photo);
  assert.equal(referenceAnalysis({ ...ref, opening: "scene" }, posts, choices).match, scene);
  assert.equal(referenceAnalysis(ref, [], choices).match, undefined);
});
