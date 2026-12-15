const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const test = require("node:test");
const { chromium } = require(process.argv[2] || "playwright");

test("recover on mobile and review short chapters on desktop", async () => {
  const browser = await chromium.launch();
  try {
    const page = await browser.newPage({ viewport: { width: 320, height: 640 } });
    page.setDefaultTimeout(5000);
    const errors = [];
    page.on("pageerror", (e) => errors.push(e.message));
    let offline = false, rendered = false;
    const project = {
      id: 8, trip: 1, title: "Test", kind: "vlog", assets: [1, 2], modified: 1,
      outputs: ["timeline-test"],
    };
    const chapters = [{ title: "Start", frame: 0 }, { title: "Koniec", frame: 60 }];
    await page.route("**/*", (route) => {
      const req = route.request();
      const { origin, pathname } = new URL(req.url());
      if (origin !== "https://studio.invalid" || req.method() !== "GET") {
        errors.push(req.method() + " " + origin);
        return route.abort();
      }
      const reply = (json) => route.fulfill({ json });
      if (pathname === "/api/library") return reply({
        items: [1, 2].map((id) => ({ id, kind: "video", collection: "A", duration: 2000 })),
        boards: [], visuals: {}, days: {}, playable: rendered ? [1, 2] : [1],
        trips: [{ id: 1, name: "Test", collections: ["A"] }],
      });
      if (pathname === "/api/projects/1")
        return offline ? route.fulfill({ status: 503 }) : reply({ projects: [project], albums: [] });
      if (pathname === "/api/cuts") return reply(rendered ? [{
        name: "Test", slug: "timeline-test", family: "timeline-test", assets: [1, 2],
        frames: 120, modified: 1, chapters,
      }] : []);
      if (pathname === "/api/slate/1") return reply({
        revision: "a", recent: [], stories: ["cinematic", "vlog"].map((format) => ({
          format, title: format, gaps: {}, hook: "Start",
          beats: [{ asset: 1, start_ms: 0, frames: 60, camera: 1, event: 1 }],
        })),
      });
      if (pathname.startsWith("/api/")) return reply([]);
      const asset = path.join(__dirname, "../src/web", pathname === "/" ? "index.html" : pathname);
      return fs.existsSync(asset) ? route.fulfill({ path: asset }) : route.abort();
    });
    await page.goto("https://studio.invalid/#trip-1/projects");
    await page.locator("#journey summary").click();
    const steps = page.locator("#journeySteps");
    await steps.getByText(/Brakuje kopii/).waitFor();
    assert.equal(await steps.getByText(/Ostatni film/).count(), 0);
    assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
    await steps.getByText("Zaplanuj vlog").click();
    await page.locator("#slateGrid details[open] summary").filter({ hasText: "vlog" }).waitFor();
    offline = true;
    await page.locator("#journeyRefresh").click();
    await page.getByText(/Brak połączenia · odśwież/).waitFor();
    assert.equal(await steps.locator("button").count(), 0);
    offline = false;
    rendered = true;
    await page.locator("#journeyRefresh").click();
    await page.getByText(/Podglądy: 2\/2 · Formaty z filmem: 1\/2/).waitFor();
    await page.setViewportSize({ width: 1280, height: 800 });
    await steps.getByText(/Ostatni film/).click();
    await page.locator("#screening[open] #chapters button").last().waitFor();
    assert.deepEqual(await page.locator("#chapters button").evaluateAll(
      (buttons) => buttons.map((b) => b.dataset.start)), ["0", "2"]);
    assert.deepEqual(errors, []);
  } finally {
    await browser.close();
  }
});
