// Optional argument points to an existing local Playwright installation.
const assert = require("node:assert/strict");
const path = require("node:path");
const { chromium } = require(process.argv[2] || "playwright");

async function review(browser) {
  const page = await browser.newPage({
    viewport: { width: 360, height: 780 },
    isMobile: true,
    hasTouch: true,
  });
  page.setDefaultTimeout(5000);
  const errors = [],
    sent = [];
  page.on("pageerror", (e) => errors.push(e.message));
  const items = [1, 2, 3, 4].map((id) => ({
    id,
    collection: "trip",
    duration: id > 2 ? 8000 : 1,
    keywords: [],
    tags: "",
    kind: id > 2 ? "video" : "photo",
    path: id + (id > 2 ? ".mp4" : ".jpg"),
    revision: id > 2 ? null : "revision-" + id,
  }));
  await page.route("**/*", (route) => {
    const request = route.request();
    const url = new URL(request.url()).pathname;
    if (url === "/" || /^\/[a-z-]+\.(js|css)$/.test(url))
      return route.fulfill({
        path: path.join(
          __dirname,
          "../src/web",
          url === "/" ? "index.html" : url,
        ),
      });
    if (url === "/api/library")
      return route.fulfill({
        json: {
          items,
          boards: [],
          trips: [],
          days: {},
          visuals: {},
          playable: [3, 4],
        },
      });
    if (url.startsWith("/api/photos/")) {
      const id = Number(url.split("/").pop());
      return route.fulfill({
        json: {
          revision: "revision-" + id,
          has_time: false,
          ambiguous: true,
          full: true,
          exif: "ISO 400",
          font: true,
          alternatives: [3 - id],
          albums: [],
          suggested: [id],
          clips: [3, 4].map((asset) => ({
            asset,
            gap: null,
            visual: true,
            match_ms: 4500,
            focus: 37,
            start_ms: 1500,
            frames: 90,
            lines: [],
          })),
        },
      });
    }
    if (url === "/api/photo-story") {
      sent.push(request.postDataJSON());
      return route.fulfill({ json: { slug: "story-" + sent.length } });
    }
    return route.fulfill({ status: 404 });
  });
  await page.goto("http://localhost/#photo-1");
  await page.waitForSelector("#photoClips article");
  assert.equal(await page.locator("#photoSequence article").count(), 0);
  await page
    .locator("#photoClips article")
    .last()
    .getByText("Dodaj do rolki")
    .tap();
  const start = page.locator("#photoSequence input[type=number]");
  await start.fill("2.345");
  await start.blur();
  await page.locator("#revealOptions summary").tap();
  await page.locator("#showExif").check();
  await page.locator("#batchStories summary").tap();
  await page.locator("#queueStory").tap();
  await page.selectOption("#photoAlternate", "2");
  await page.locator("#queueStory").tap();
  assert.equal(await page.locator("#storyQueue > div").count(), 2);
  assert.ok(
    await page
      .locator("#photography")
      .evaluate((el) => el.scrollWidth <= el.clientWidth),
  );
  await page.locator("#renderBatch").tap();
  await page.getByText("Gotowe. Rolki znajdziesz w projektach.").waitFor();
  assert.deepEqual(
    sent.map((s) => s.photo.id),
    [1, 2],
  );
  for (const story of sent) {
    assert.equal(story.clips[0].asset, 4);
    assert.equal(story.clips[0].start_ms, 2345);
    assert.equal(story.clips[0].focus, 37);
    assert.ok(story.reveal.full && story.reveal.exif);
  }
  assert.deepEqual(errors, []);
}

(async () => {
  const browser = await chromium.launch();
  try {
    await review(browser);
  } finally {
    await browser.close();
  }
})();
