const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const { chromium } = require(process.argv[2] || "playwright");

test("mobile sound panel switches one loop and clears it on close", async () => {
  const browser = await chromium.launch();
  try {
    const page = await browser.newPage({ viewport: { width: 320, height: 640 }, hasTouch: true });
    const web = path.join(__dirname, "../src/web");
    const html = fs.readFileSync(path.join(web, "index.html"), "utf8").replace(/<script.*?<\/script>/gs, "");
    const errors = [], requests = [];
    page.on("pageerror", e => errors.push(e.message));
    page.setDefaultTimeout(5000);
    await page.route("**/*", route => {
      const url = new URL(route.request().url());
      assert.equal(url.origin, "https://studio.invalid");
      if (url.pathname === "/") return route.fulfill({ contentType: "text/html", body: html });
      if (url.pathname === "/api/sound/demo/compare") {
        assert.equal(route.request().headers()["x-cinebase"], "1");
        requests.push(route.request().postDataJSON());
        return route.fulfill({ body: Buffer.alloc(48000 * 8) });
      }
      if (["/studio.css", "/workspace.css", "/music.js", "/elevenlabs.js"].includes(url.pathname))
        return route.fulfill({ path: path.join(web, url.pathname) });
      return route.abort();
    });
    await page.goto("https://studio.invalid");
    await page.evaluate(() => {
      window.$ = id => document.getElementById(id);
      window.preview = $("preview");
      window.state = { items: [] };
      window.narration = { busy: () => false, load() {} };
      window.element = (tag, text) => Object.assign(document.createElement(tag), { textContent: text });
      window.action = (text, onclick) => Object.assign(element("button", text), { onclick });
      window.api = async () => ({
        sound: { cleanup: { strength: 45 } }, speech_cleanup: { state: "ready", events: [45] },
        comparison: true, frames: 30, events: [{ speech: true, at: 0, lead: 0, tail: 0 }],
        mix_quality: { integrated_lufs: Math.fround(-14.4), true_peak_dbtp: Math.fround(-0.2), warnings: [{ start: 5, end: 25, reason: "noise" }] },
        files: [], hints: [],
      });
    });
    await page.addScriptTag({ url: "/music.js" });
    await page.addScriptTag({ url: "/elevenlabs.js" });
    await page.evaluate(() => {
      musicCuts = [{ slug: "demo", frames: 30 }];
      $("revision").add(new Option("Wersja", "demo"));
      $("screening").showModal();
      $("scorePanel").hidden = false;
      $("finishTools").open = $("soundDesk").open = true;
    });
    await page.getByText("B · Z AI").click();
    await page.getByText(/Pętla 0\.00/).waitFor();
    await page.getByText("A · Bez AI").click();
    assert.equal(await page.locator("#mixDry").getAttribute("aria-pressed"), "true");
    assert.deepEqual(requests, [{ start: 0 }]);
    assert.equal((await page.locator("#mixSummary").innerText()).split("\n")[0], "-14.4 LUFS · szczyt -0.2 dBTP");
    assert.equal(await page.evaluate(() => mixSummary({ integrated_lufs: null, true_peak_dbtp: null })[0]), "— LUFS · szczyt — dBTP");
    assert.match(await page.locator("#mixWarnings").innerText(), /45%/);
    assert.match(await page.locator("#mixWarnings").innerText(), /Szum/);
    assert.ok(await page.locator("#mixCheck").evaluate(el => el.scrollWidth <= el.clientWidth && el.getBoundingClientRect().right <= innerWidth));
    await page.evaluate(() => {
      const variants = [];
      window.calls = [];
      window.api = async (path, body) => {
        calls.push(path);
        const id = "a".repeat(64);
        if (path === "elevenlabs") return { enabled: true, remaining: 10, daily_limit: 10, variants };
        if (path.endsWith("/prepare")) return { ...body, id, state: "confirmation_required" };
        if (path.endsWith("/generate") && body.confirm_cost && body.id === id) {
          variants.push({ ...body.spec, id, state: "cached", file: "eleven-" + id + ".wav" });
          return variants[0];
        }
        throw Error();
      };
      $("elevenDesk").open = true;
    });
    await page.locator("#elevenExample").click();
    assert.deepEqual(await page.evaluate(() => calls), ["elevenlabs"]);
    await page.locator("#elevenSeconds").fill("3");
    await page.locator("#elevenPrepare").click();
    await page.locator("#elevenPay").waitFor();
    assert.ok(await page.locator("#elevenDesk").evaluate(el => el.scrollWidth <= el.clientWidth && el.getBoundingClientRect().right <= innerWidth));
    await page.locator("#elevenVariant").fill("2");
    assert.equal(await page.locator("#elevenPay").isVisible(), false);
    await page.locator("#elevenPrepare").click();
    await page.locator("#elevenPay").click();
    await page.locator("#elevenUse").click();
    assert.equal(await page.evaluate(() => window.generatedAudio.track()), "eleven-" + "a".repeat(64) + ".wav");
    assert.deepEqual(await page.evaluate(() => calls), ["elevenlabs", "elevenlabs/prepare", "elevenlabs/prepare", "elevenlabs/generate", "elevenlabs"]);
    await page.evaluate(() => $("soundDesk").open = false);
    await page.waitForFunction(() => $("mixStop").hidden && !$("mixStatus").textContent);
    assert.deepEqual(errors, []);
  } finally {
    await browser.close();
  }
});
