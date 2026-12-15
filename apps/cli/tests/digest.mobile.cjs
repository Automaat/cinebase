// Run with Node and Playwright's Chromium. All requests stay in the fixture.
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const { test } = require("node:test");
const { chromium } = require("playwright");

test("mobile trip inbox survives disconnection and refreshes on resume", async () => {
  const browser = await chromium.launch();
  try {
    const page = await browser.newPage({ viewport: { width: 320, height: 640 } });
    page.setDefaultTimeout(5000);
    const errors = [];
    page.on("pageerror", (e) => errors.push(e.message));
    const fixture = {
      date: "2026-03-29", delivery: "disabled",
      backup: { enabled: true, failed: true, ageSeconds: 90000 },
      groups: [{
        trip: 1, name: "Próba", events: 3, jpeg: 1, quote: 2, broll: 2,
        sources: [{
          name: "<img>" + "x".repeat(120), active: true,
          imports: { nas: true, today: 24, ready: 39, online: false, failed: 1 },
        }],
      }],
    };
    let offline = false;
    await page.route("**/*", (route) => {
      const file = new URL(route.request().url()).pathname;
      if (file === "/api/digest") return offline ? route.abort() : route.fulfill({ json: fixture });
      if (file === "/api/library") return route.fulfill({ json: {
        items: [], boards: [], trips: [{ id: 1, name: "Próba", collections: [] }],
        playable: [], visuals: {}, days: {},
      } });
      if (file === "/api/events/1") return route.fulfill({ json: { trip: 1, events: [] } });
      if (file.startsWith("/api/")) return route.fulfill({ json: [] });
      const asset = path.join(__dirname, "../src/web", file === "/" ? "index.html" : file);
      return fs.existsSync(asset) ? route.fulfill({ path: asset }) : route.abort();
    });
    await page.goto("http://127.0.0.1:8787/");
    await page.locator("#tripDigest summary").click();
    const card = page.locator("#digestGroups");
    await card.getByText("Podłącz ponownie", { exact: false }).waitFor();
    assert.match(await card.innerText(), /dzisiaj: 24/);
    assert.match(await card.innerText(), /Błędy zadań: 1/);
    assert.equal(await card.locator("img").count(), 0);
    assert.equal(await card.locator("a").getAttribute("href"), "#trip-1/events");
    assert.match(await page.locator("#digestStatus").innerText(), /1 d temu.*Błąd kopii.*tylko w Studio/);
    for (const width of [320, 390]) {
      await page.setViewportSize({ width, height: 700 });
      assert.ok(await page.locator("#tripDigest").evaluate((el) =>
        el.scrollWidth <= el.clientWidth && el.getBoundingClientRect().right <= innerWidth));
      assert.ok((await card.locator("button").boundingBox()).height >= 44);
    }
    const resume = () => page.evaluate(() => window.dispatchEvent(new Event("online")));
    offline = true;
    await resume();
    await page.getByText("Wyświetlam ostatnie dane", { exact: false }).waitFor();
    assert.match(await card.innerText(), /dzisiaj: 24/);
    offline = false;
    Object.assign(fixture.groups[0].sources[0].imports, { today: 25, online: true, failed: 0 });
    fixture.delivery = "failed";
    await resume();
    await card.getByText("dzisiaj: 25", { exact: false }).waitFor();
    assert.doesNotMatch(await card.innerText(), /Podłącz ponownie/);
    assert.match(await page.locator("#digestStatus").innerText(), /Studio ponowi próbę/);
    fixture.delivery = "unsaved";
    await resume();
    await page.getByText("Studio ponowi zapis potwierdzenia", { exact: false }).waitFor();
    assert.doesNotMatch(await page.locator("#digestStatus").innerText(), /ntfy/);
    fixture.delivery = "unavailable";
    await resume();
    await page.getByText("Sprawdź czas systemowy", { exact: false }).waitFor();
    await card.locator("a").click();
    await page.waitForURL("**/#trip-1/events");
    await page.locator("#eventPanel").waitFor();
    assert.equal(await page.locator("#workspaceName").innerText(), "Próba");
    assert.equal(await page.locator("#tripDigest").evaluate((el) => el.open), false);
    fixture.groups[0].events = 0;
    await page.locator("#tripDigest summary").click();
    await card.getByRole("link", { name: "Otwórz wyjazd" }).press("Enter");
    await page.waitForURL("**/#trip-1");
    await page.locator("#tripLibrary").waitFor();
    assert.equal(await page.locator("#tripDigest").evaluate((el) => el.open), false);
    assert.deepEqual(errors, []);
  } finally {
    await browser.close();
  }
});
