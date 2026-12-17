const assert = require("node:assert/strict");
const path = require("node:path");
const test = require("node:test");
const { chromium } = require(process.argv[2] || "playwright");

test("compare three openings with one keyboard scrubber on a narrow phone", async () => {
  const browser = await chromium.launch();
  try {
    const page = await browser.newPage({ viewport: { width: 320, height: 640 }, hasTouch: true });
    const errors = [];
    page.on("pageerror", e => errors.push(e.message));
    page.setDefaultTimeout(5000);
    await page.route("**/*", route => {
      const url = new URL(route.request().url());
      if (url.origin !== "https://studio.invalid") {
        errors.push(url.origin);
        return route.abort();
      }
      if (url.pathname === "/") return route.fulfill({
        contentType: "text/html",
        headers: {"content-security-policy": "default-src 'self'; img-src 'self' data:"},
        body: '<link rel="stylesheet" href="/studio.css"><link rel="stylesheet" href="/workspace.css">' +
          '<details class="timelineHistory" open><section class="openings"></section></details>' +
          '<button aria-label="Menu"><svg width="32" height="32"></svg></button>',
      });
      const file = {
        "/studio.css": "../src/web/studio.css",
        "/workspace.css": "../src/web/workspace.css",
        "/openings.js": "../../remotion/node_modules/.openings.js",
      }[url.pathname];
      return file ? route.fulfill({ path: path.join(__dirname, file) }) : route.abort();
    });
    await page.goto("https://studio.invalid");
    await page.evaluate(async () => {
      const { mount } = await import("/openings.js");
      mount(document.querySelector(".openings"), {
        shots: 2,
        preview: async ({start, end, ...props}) => {
          if (props.location === "stale") throw { status: 409 };
          return { version: 1, fps: 30, frames: 90, props, fingerprint: "stamp", renderer: false };
        },
        save: choice => { window.saved = choice; },
      });
    });
    const button = name => page.getByRole("button", { name, exact: true });
    await button("Dodaj kopię").tap();
    assert(await button("Dodaj kopię").isDisabled());
    await page.getByLabel("Tytuł", {exact: true}).fill("Łódź");
    await page.getByLabel("Krój tytułu").selectOption("serif");
    await page.getByLabel("Pierwsza klatka").fill("1");
    await page.getByLabel("Koniec (bez tej klatki)").fill("2");
    const screens = page.locator(".openingScreen");
    assert.equal(await screens.count(), 3);
    await page.getByText("Renderer niedostępny").nth(2).waitFor();
    assert.equal(await screens.nth(2).innerText(), "");
    const range = page.getByRole("slider");
    await range.press("ArrowRight");
    await screens.nth(2).getByText("Łódź").waitFor();
    assert((await screens.allInnerTexts()).every(Boolean));
    const pin = await screens.nth(2).locator("svg").evaluate(svg => {
      const panel = getComputedStyle(svg.parentElement);
      return {
        width: parseFloat(getComputedStyle(svg).width),
        height: getComputedStyle(svg).height,
        available: parseFloat(panel.width) - parseFloat(panel.paddingLeft) - parseFloat(panel.paddingRight),
      };
    });
    assert.equal(pin.height, "54px");
    assert(Math.abs(pin.width - pin.available) < 1);
    const icon = await button("Menu").locator("svg").boundingBox();
    assert.equal(icon.width, 17);
    assert.equal(icon.height, 17);
    await range.press("ArrowRight");
    assert.equal(await screens.nth(2).innerText(), "");
    await button("Zapisz C").press("Enter");
    assert.deepEqual(await page.evaluate(() => window.saved), {
      design: {composition: "LocationIntro", color: "amber", start: 1, end: 2, location: "Łódź", serif: true},
      fingerprint: "stamp",
    });
    assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
    await page.getByLabel("Tytuł", {exact: true}).fill("stale");
    assert(await button("Zapisz C").isDisabled());
    await page.getByText(/Projekt zmieniony/).waitFor();
    assert(await button("Zapisz C").isDisabled());
    await button("Usuń wariant").press("Space");
    assert.equal(await screens.count(), 2);
    assert.deepEqual(errors, []);
  } finally {
    await browser.close();
  }
});
