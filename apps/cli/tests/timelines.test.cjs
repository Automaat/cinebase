const assert = require("node:assert/strict");
const { readFileSync } = require("node:fs");
const { join } = require("node:path");
const { test } = require("node:test");
const { runInNewContext } = require("node:vm");

test("timelapse orders JPEGs by numeric filename across directories", () => {
  const script = readFileSync(join(__dirname, "../src/web/timelines.js"), "utf8");
  const compare = runInNewContext(script + "\ncompareSequencePhotos", {
    window: { addEventListener() {} },
  });
  const photos = ["day1/IMG_10.jpg", "day2/IMG_2.jpg", "day1/IMG_2.jpg", "day3/IMG_1.jpg"]
    .map((path, id) => ({ path, id }));
  assert.deepEqual(photos.sort(compare).map((photo) => photo.id), [3, 2, 1, 0]);
});
