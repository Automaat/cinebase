const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const test = require("node:test");
const { chromium } = require("playwright");

test("private mobile publication planning uses local requests only", async () => {
  const browser = await chromium.launch();
  try {
    const page = await browser.newPage({ viewport: { width: 320, height: 640 } });
    page.setDefaultTimeout(5000);
    const errors = [];
    page.on("pageerror", (e) => errors.push(e.message));
    const journal = { references: {}, calendar: {} };
    let revision = 0;
    await page.route("**/*", (route) => {
      const req = route.request();
      const { origin, pathname } = new URL(req.url());
      if (origin !== "https://studio.invalid") {
        errors.push(origin);
        return route.abort();
      }
      if (pathname === "/api/library")
        return route.fulfill({
          json: {
            items: [],
            boards: [],
            trips: [{ id: 1, name: "Próba", collections: [] }],
            playable: [],
            visuals: {},
            days: {},
          },
        });
      if (pathname === "/api/projects/1")
        return route.fulfill({ json: { projects: [], albums: [] } });
      if (pathname === "/api/publications/1") {
        if (req.method() === "GET")
          return route.fulfill({ json: { revision, journal, candidates: [] } });
        const body = req.postDataJSON();
        const c = body.change;
        if (body.revision !== revision || req.headers()["x-cinebase"] !== "1") errors.push("write");
        if (c.op === "add" && c.reference.url.startsWith("http:"))
          return route.fulfill({ status: 422 });
        if (c.op === "add") journal.references[1] = c.reference;
        else if (c.op === "plan")
          journal.calendar["1-2"] = {
            ...c,
            published: false,
            metrics: { saves: null, shares: null, retention: null },
          };
        else if (c.op === "schedule") journal.calendar[c.id].published = c.published;
        else if (c.op === "import") {
          if (c.data !== "id,retention,saves,shares\n1-2,0,,8") errors.push("data");
          Object.assign(journal.calendar["1-2"].metrics, { retention: 0, shares: 8 });
        } else errors.push("op");
        return route.fulfill({ json: ++revision });
      }
      if (pathname.startsWith("/api/")) return route.fulfill({ json: [] });
      const asset = path.join(__dirname, "../src/web", pathname === "/" ? "index.html" : pathname);
      return fs.existsSync(asset) ? route.fulfill({ path: asset }) : route.abort();
    });
    await page.goto("https://studio.invalid/#trip-1/projects");
    await page.locator("#publications summary").click();
    const ref = page.locator("#referenceForm");
    await ref.locator("[name=title]").fill("<img> travel");
    await ref.locator("[name=url]").fill("http://example.org/ref");
    await ref.locator("[name=hook]").fill("Test");
    await ref.locator("[name=seconds]").fill("2, 4, 2");
    await ref.locator("button").click();
    await page.getByText(/Sprawdź link HTTPS/).waitFor();
    assert.equal(await ref.locator("[name=title]").inputValue(), "<img> travel");
    await ref.locator("[name=url]").fill("https://example.org/" + "a".repeat(150));
    await ref.locator("button").click();
    await page.getByText(/otwarcie 25%/).waitFor();
    assert.equal(await page.locator("#publicationLibrary img").count(), 0);
    const plan = page.locator("#publicationForm");
    await plan.locator("select").selectOption("1");
    await plan.locator("[name=title]").fill("Test");
    await plan.locator("[name=day]").fill("2026-03-19");
    await plan.locator("button").click();
    await page.getByText("Oznacz jako opublikowane").click();
    await page.getByText("Cofnij do planu").waitFor();
    await page.locator("#metricsForm textarea").fill("id,retention,saves,shares\n1-2,0,,8");
    await page.getByText("Importuj wyniki").click();
    await page.getByText("Retencja 0% · zapisy — · udostępnienia 8").waitFor();
    for (const width of [320, 390]) {
      await page.setViewportSize({ width, height: 700 });
      assert.ok(
        await page
          .locator("#publications")
          .evaluate(
            (el) =>
              el.scrollWidth <= el.clientWidth && el.getBoundingClientRect().right <= innerWidth,
          ),
      );
    }
    assert.deepEqual(errors, []);
  } finally {
    await browser.close();
  }
});
