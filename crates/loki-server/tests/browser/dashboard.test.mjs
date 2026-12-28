// What only a real browser can show: layout, focus, scrolling, dialogs, live updates.
// Build LOKI, then: node --test crates/loki-server/tests/browser/dashboard.test.mjs
import assert from "node:assert/strict";
import { createServer } from "node:http";
import { after, afterEach, before, describe, test } from "node:test";
import { DESK, OVERFLOW, PHONE, SMALL, missing, sleep, startChrome, startLoki } from "./harness.mjs";

describe("dashboard", { skip: missing }, () => {
  let loki, page;
  before(async () => { loki = await startLoki(); page = await startChrome(loki.base); });
  after(async () => { await page?.stop(); await loki?.stop(); });
  afterEach(() => assert.deepEqual(page.errors.splice(0), [], "errors in the page"));
  const show = async (url, size = DESK, who = loki.owner) => { await page.size(...size); await page.signIn(who); await page.open(url); };
  const text = selector => page.run(`return document.querySelector(${JSON.stringify(selector)})?.innerText ?? ""`);
  const names = () => page.run(`return [...document.querySelectorAll(".launcher .tile-title")].map(e => e.innerText.trim())`);

  test("no page is wider than the window", async () => {
    const pages = ["/", "/apps", "/shares", `/shares/${loki.ids["Family archive"]}`, "/repositories", `/repositories/${loki.repo}`, `/repositories/${loki.repo}?tab=settings`, "/vault", "/routes", "/accounts", "/activity", "/settings", "/account", "/account?tab=security", "/account?tab=devices", "/pair"];
    for (const [name, size] of Object.entries({ small: SMALL, phone: PHONE, tablet: [820, 1180, true, 1], desk: DESK })) {
      await show("/", size);
      for (const url of pages) { await page.open(url); assert.deepEqual(await page.run(OVERFLOW), [], `${name} ${url}`); }
    }
  });

  test("signed-out pages have no navigation", async () => {
    await show("/login", PHONE, null);
    assert.equal(await page.run(`return document.body.classList.contains("guest") && !document.querySelector("#tabbar a") && getComputedStyle(document.querySelector("#search-open")).display === "none"`), true);
    assert.deepEqual(await page.run(OVERFLOW), []);
  });

  test("the phone drawer opens, closes and leaves the page usable", async () => {
    await show("/", PHONE);
    await page.click("#tabbar button");
    await page.wait(`document.body.classList.contains("drawer-open") && document.querySelector("#workspace").inert && document.querySelector("#sidebar").contains(document.activeElement)`);
    await sleep(350);
    await page.clickAt(382, 300);
    await page.wait(`!document.body.classList.contains("drawer-open") && !document.querySelector("#workspace").inert`);
    await sleep(350);
    await page.click("#tabbar button");
    await sleep(350);
    await page.click('#navigation a[href="/vault"]');
    await page.wait(`location.pathname === "/vault" && !document.body.classList.contains("drawer-open")`);
  });

  test("Back returns to where the page was scrolled", async () => {
    await show("/activity", [1440, 500]);
    await page.run(`scrollTo(0, 300)`);
    await page.wait(`scrollY === 300`);
    await page.click('#navigation a[href="/vault"]');
    await page.wait(`document.querySelector("h1").innerText === "Key vault" && scrollY === 0`);
    await page.run(`history.back()`);
    await page.wait(`location.pathname === "/activity" && Math.abs(scrollY - 300) < 5`);
  });

  test("rapid navigation ends on the last page", async () => {
    await show("/");
    await page.run(`const links = [...document.querySelectorAll("#navigation a")]; for (let i = 0; i < 60; i++) { links[i % links.length].click(); await new Promise(r => setTimeout(r, i % 3 * 15)); } document.querySelector('#navigation a[href="/vault"]').click()`);
    await page.wait(`document.querySelector("h1").innerText === "Key vault" && !document.querySelector("#progress.on")`);
    await sleep(500);
    assert.equal(await text("h1"), "Key vault");
  });

  test("settings links keep unsaved edits", async () => {
    await show("/settings");
    await page.run(`document.querySelector("input[name=name]").value = "Unsaved"`);
    await page.click('.settings-nav a[href="#backups"]');
    await page.wait(`scrollY > 200`);
    assert.equal(await page.run(`return document.querySelector("input[name=name]").value`), "Unsaved");
  });

  test("a mistake in a dialog is explained above it, and keeps what was typed", async () => {
    await show("/shares", PHONE);
    await page.click("[data-action=share-new]");
    await page.wait(`document.querySelector("#dialog").open`);
    await sleep(300);
    await page.run(`const f = document.querySelector("#dialog form"); f.elements.name.value = "x"; f.elements.root.value = "/nowhere/at/all"; f.elements.name.dispatchEvent(new Event("input", { bubbles: true })); f.requestSubmit()`);
    await page.wait(`document.querySelector("#toast").matches(":popover-open")`);
    assert.match(await text("#toast"), /readable directory/);
    await page.clickAt(200, 10);
    await sleep(300);
    assert.equal(await page.run(`return document.querySelector("#dialog").open && document.querySelector("#dialog form").elements.name.value`), "x");
    assert.deepEqual(await page.run(OVERFLOW), []);
  });

  test("patching a list gives the wanted list and keeps its items", async () => {
    await show("/");
    assert.equal(await page.run(`
      const { morph } = await import(document.querySelector("script[src$='app.js']").src.replace("app.js", "lib/core.js"));
      const pick = n => Math.floor(Math.random() * n), box = document.createElement("div"), want = document.createElement("div");
      const make = () => [...Array(8).keys()].sort(() => Math.random() - .5).slice(0, pick(9)).map(k => '<p data-key="' + k + '">' + pick(3) + "</p>" + ["", "text", "<b>x</b>", "<i>y</i>"][pick(4)]).join("");
      for (let i = 0; i < 1000; i++) {
        const before = Object.fromEntries([...box.querySelectorAll("[data-key]")].map(n => [n.dataset.key, n]));
        want.innerHTML = make();
        morph(box, want.innerHTML);
        if (box.innerHTML !== want.innerHTML) return box.innerHTML + " is not " + want.innerHTML;
        for (const n of box.querySelectorAll("[data-key]")) if (before[n.dataset.key] && before[n.dataset.key] !== n) return "replaced " + n.dataset.key;
      }
      return "ok";`), "ok");
  });

  test("a member's page follows what they are given, and lose", async () => {
    await show("/", DESK, loki.member);
    assert.equal(await page.run(`return document.body.innerText.includes("Family archive")`), false);
    await page.run(`window.same = true`);
    const share = loki.ids["Family archive"];
    await loki.owner.act("resource-access", { visibility: "members", grants: [] }, share);
    await page.wait(`document.querySelector("#main").innerText.includes("Family archive")`);
    await loki.owner.act("resource-access", { visibility: "restricted", grants: [] }, share);
    await page.wait(`!document.querySelector("#main").innerText.includes("Family archive")`);
    assert.equal(await page.run(`return window.same`), true, "the page was not reloaded");
  });

  test("changes wait while a dialog is open", async () => {
    await show("/accounts");
    await page.click("[data-action=group-new]");
    await page.wait(`document.querySelector("#dialog").open`);
    await loki.owner.act("group-create", { name: "Late arrivals" });
    await sleep(1500);
    assert.equal(await page.run(`return document.querySelector("#dialog").open && !document.querySelector("#main").innerText.includes("Late arrivals")`), true);
    await page.click("#dialog-close");
    await page.wait(`document.querySelector("#main").innerText.includes("Late arrivals")`);
  });

  test("a service shows when it goes down and comes back", async () => {
    const id = loki.ids.Jellyfin;
    const upstream = (await loki.owner.call("/api/state")).resources.find(r => r.id === id).upstream;
    await show("/");
    await loki.owner.act("route-action", { operation: "enable" }, id).catch(error => assert.fail(`Could not enable the route: ${error.message}`));
    const tile = `document.querySelector('.launch[data-key="${id}"]')`;
    await page.wait(`${tile}.innerText.includes("Down") && ${tile}.classList.contains("needs-attention")`, 20000);
    const service = createServer((_, response) => response.end("ok")).listen(Number(new URL(upstream).port), "127.0.0.1");
    try { await page.wait(`${tile}.querySelector(".status").innerText.trim() === "Up"`, 25000); }
    finally { service.closeAllConnections(); service.close(); }
  });

  test("pinned things come first, in the order they were dragged to", async () => {
    await show("/");
    await page.click("[data-action=arrange]");
    await page.wait(`document.querySelector("#dialog").open`);
    await sleep(300);
    const pin = async name => page.click(`[data-pin="${loki.ids[name]}"] [data-action=pin-toggle]`);
    for (const name of ["Jellyfin", "Music", "Home Assistant"]) await pin(name);
    const grip = name => `[data-pin="${loki.ids[name]}"] .arrange-grip`;
    const [x, from] = await page.point(grip("Home Assistant")), [, to] = await page.point(grip("Jellyfin"));
    await page.mouse("mousePressed", x, from);
    for (let i = 1; i <= 8; i++) await page.mouse("mouseMoved", x, from + (to - 12 - from) * i / 8);
    await page.mouse("mouseReleased", x, to - 12);
    await page.click(`[data-pin="${loki.ids.Jellyfin}"] [data-action=pin-down]`);
    await page.click("#dialog button[type=submit]");
    await page.wait(`!document.querySelector("#dialog").open && document.querySelectorAll(".launcher .tile-title").length === 3`);
    assert.deepEqual(await names(), ["Home Assistant", "Music", "Jellyfin"]);
    await page.open("/");
    assert.deepEqual(await names(), ["Home Assistant", "Music", "Jellyfin"]);
  });

  test("Ctrl+K finds things and opens them from the keyboard", async () => {
    await show("/");
    const open = async query => {
      await page.press("k", 2);
      await page.wait(`document.querySelector("#palette").open && document.activeElement.id === "palette-input"`);
      await page.wait(`document.querySelector("#palette-results").innerText.includes("bifrost")`);
      await page.type(query);
      return text('#palette-results [aria-selected="true"] .palette-name');
    };
    assert.equal(await open("bifr"), "bifrost");
    await page.press("Enter");
    await page.wait(`location.pathname === "/repositories/${loki.repo}" && !document.querySelector("#palette").open`);
    assert.equal(await open("two-factor"), "Security");
    await page.press("Escape");
    await page.wait(`!document.querySelector("#palette").open`);
    assert.equal(await open("backups"), "Backups");
    await page.press("Enter");
    await page.wait(`location.pathname === "/settings" && scrollY > 200`);
    assert.equal(await open("allfather"), "Odin Allfather");
    await page.press("Enter");
    await page.wait(`document.querySelector("#dialog").open && document.querySelector("#dialog").innerText.includes("Odin")`);
  });

  test("search offers members only what they can open", async () => {
    await show("/", PHONE, loki.member);
    await page.click("#search-open");
    await page.wait(`document.querySelector("#palette").open`);
    await sleep(500);
    assert.deepEqual(await page.run(OVERFLOW), []);
    const listed = await text("#palette-results");
    for (const hidden of ["Family archive", "bifrost", "Server settings", "Raiders", "freya"]) assert.ok(!listed.includes(hidden), hidden);
    await page.type("nothing like this");
    assert.match(await text("#palette-results"), /Nothing called/);
  });
});
