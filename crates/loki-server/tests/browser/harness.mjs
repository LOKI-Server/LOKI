// A throwaway LOKI and a headless Chrome for the tests beside this file. No packages:
// Chrome is driven over its DevTools protocol with Node's own WebSocket (Node 22+).
import { spawn } from "node:child_process";
import { existsSync } from "node:fs";
import { mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import path from "node:path";

const windows = process.platform === "win32";
const root = path.resolve(import.meta.dirname, "../../../..");
const server = process.env.LOKI_SERVER || path.join(root, "target/debug", windows ? "loki-server.exe" : "loki-server");
const chrome = process.env.CHROME || [
  "C:/Program Files/Google/Chrome/Application/chrome.exe", "C:/Program Files (x86)/Google/Chrome/Application/chrome.exe",
  "C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe", "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
  "/usr/bin/google-chrome", "/usr/bin/chromium", "/usr/bin/chromium-browser",
].find(file => existsSync(file));

/** Why the tests can't run here, or false. */
export const missing = !chrome ? "Chrome was not found. Set CHROME to its path."
  : !existsSync(server) ? "Build LOKI first: cargo build -p loki-server"
  : typeof WebSocket === "undefined" ? "Node 22 or newer is needed." : false;

export const sleep = ms => new Promise(done => setTimeout(done, ms));
/** Waits until `check` gives something truthy, and returns that. */
export async function until(check, what, ms = 10000) {
  const end = Date.now() + ms;
  let last;
  while (Date.now() < end) {
    try { const value = await check(); if (value) return value; last = value; } catch (error) { last = error; }
    await sleep(50);
  }
  throw new Error(`Timed out waiting for ${what}: ${last?.message ?? last}`);
}
const freePort = () => new Promise(done => { const probe = createServer().listen(0, "127.0.0.1", () => { const { port } = probe.address(); probe.close(() => done(port)); }); });

/** Someone using LOKI's API with their own session. */
export class Client {
  constructor(base) { this.base = base; this.cookies = new Map(); this.csrf = ""; }
  get cookie() { return [...this.cookies].map(([name, value]) => `${name}=${value}`).join("; "); }
  async call(url, body) {
    const headers = { cookie: this.cookie, "x-csrf-token": this.csrf, origin: this.base };
    if (body !== undefined) headers["content-type"] = "application/json";
    const response = await fetch(this.base + url, { method: body === undefined ? "GET" : "POST", headers, body: body === undefined ? undefined : JSON.stringify(body) });
    for (const line of response.headers.getSetCookie()) {
      const pair = line.split(";")[0], at = pair.indexOf("=");
      this.cookies.set(pair.slice(0, at), pair.slice(at + 1));
    }
    const text = await response.text();
    if (!response.ok) throw new Error(`${url}: ${response.status} ${text}`);
    return JSON.parse(text);
  }
  act(action, data = {}, id = "") { return this.call("/api/action", { action, id, data }); }
  async session() { this.csrf = (await this.call("/api/session")).csrf; }
  async login(username, password) {
    await this.session();
    await this.call("/api/login", { username, password, code: "" });
    await this.session();
    return this;
  }
}

/** Starts LOKI on a free port with an owner, a member, two shares and two services. */
export async function startLoki() {
  const home = await mkdtemp(path.join(tmpdir(), "loki-browser-"));
  const port = await freePort(), base = `http://127.0.0.1:${port}`, data = path.join(home, "data");
  const child = spawn(server, ["--data-dir", data, "--bind", `127.0.0.1:${port}`, "--no-tray"], { stdio: "ignore" });
  const stop = async () => {
    const gone = new Promise(done => child.once("exit", done));
    if (child.exitCode === null) { child.kill(); await gone; }
    await rm(home, { recursive: true, force: true, maxRetries: 10, retryDelay: 200 });
  };
  try {
    await until(() => fetch(base).then(r => r.ok), "LOKI to start", 30000);
    const password = "correct-horse-1", owner = new Client(base);
    await owner.session();
    const token = (await readFile(path.join(data, "setup-token.txt"), "utf8")).trim();
    await owner.call("/api/setup", { token, username: "freya", password, name: "Hearthstone", public_url: base, startup: false });
    const visitor = new Client(base);
    await visitor.session();
    await visitor.call("/api/register", { username: "odin", display_name: "Odin Allfather", email: "", password });
    await owner.login("freya", password);
    const odin = (await owner.call("/api/state")).users.find(u => u.username === "odin").id;
    await owner.act("user-status", { status: "approved" }, odin);
    const files = path.join(home, "share");
    await mkdir(path.join(files, "Music"), { recursive: true });
    for (const name of ["readme.md", "notes.txt", "a-very-long-file-name-that-goes-on-and-on-without-any-spaces-2026-final-FINAL-v2.zip"]) await writeFile(path.join(files, name), name);
    for (let i = 0; i < 40; i++) await writeFile(path.join(files, "Music", `song ${i}.mp3`), "x".repeat(i * 99));
    await owner.act("share-save", { name: "Family archive", root: files });
    await owner.act("share-save", { name: "Music", root: path.join(files, "Music") });
    await owner.act("route-save", { name: "Jellyfin", hostname: "jellyfin.example.com", upstream: `http://127.0.0.1:${await freePort()}` });
    await owner.act("route-save", { name: "Home Assistant", hostname: "home-assistant.some-long-domain.example.com", upstream: `http://127.0.0.1:${await freePort()}` });
    const repo = await owner.call("/api/repos", { name: "bifrost", upstream: null, default_branch: "main", group: null });
    // Enough history for a page that scrolls.
    for (let i = 0; i < 12; i++) await owner.act("group-create", { name: `Raiders ${i}` });
    const state = await owner.call("/api/state");
    const ids = Object.fromEntries(state.resources.map(r => [r.name, r.id]));
    return { base, owner, member: await new Client(base).login("odin", password), odin, repo: repo.id, ids, stop };
  } catch (error) { await stop(); throw error; }
}

export const PHONE = [390, 844, true, 2], SMALL = [320, 640, true, 2], DESK = [1440, 900];

export async function startChrome(base) {
  const profile = await mkdtemp(path.join(tmpdir(), "loki-chrome-"));
  const child = spawn(chrome, ["--headless=new", "--remote-debugging-port=0", `--user-data-dir=${profile}`, "--no-first-run", "about:blank"], { stdio: "ignore" });
  const exited = new Promise(done => child.once("exit", done));
  const port = await until(async () => (await readFile(path.join(profile, "DevToolsActivePort"), "utf8")).split("\n")[0], "Chrome to start", 30000);
  const target = await until(async () => (await (await fetch(`http://127.0.0.1:${port}/json`)).json()).find(t => t.type === "page"), "a tab");
  const socket = new WebSocket(target.webSocketDebuggerUrl);
  await new Promise((done, failed) => { socket.onopen = done; socket.onerror = failed; });
  let last = 0;
  const waiting = new Map(), errors = [];
  socket.onmessage = event => {
    const message = JSON.parse(event.data);
    if (message.id) {
      const { done, failed, method } = waiting.get(message.id);
      waiting.delete(message.id);
      if (message.error) failed(new Error(`${method}: ${message.error.message}`)); else done(message.result);
    } else if (message.method === "Runtime.exceptionThrown") {
      const { exception, text } = message.params.exceptionDetails;
      errors.push(exception?.description || text);
    } else if (message.method === "Log.entryAdded" && message.params.entry.source === "security") errors.push(message.params.entry.text);
  };
  const send = (method, params = {}) => new Promise((done, failed) => { waiting.set(++last, { done, failed, method }); socket.send(JSON.stringify({ id: last, method, params })); });
  for (const domain of ["Page", "Runtime", "Log", "Network"]) await send(`${domain}.enable`);
  // Without this a page in the background never thinks it has focus.
  await send("Emulation.setFocusEmulationEnabled", { enabled: true });

  /** Runs the body of an async function in the page. */
  const run = async body => {
    const { result, exceptionDetails: thrown } = await send("Runtime.evaluate", { expression: `(async()=>{${body}})()`, awaitPromise: true, returnByValue: true, userGesture: true });
    if (thrown) throw new Error(thrown.exception?.description || thrown.text);
    return result.value;
  };
  const wait = (condition, ms) => until(() => run(`return ${condition}`), condition, ms);
  const point = selector => run(`const e = document.querySelector(${JSON.stringify(selector)}); if (!e) throw new Error("No " + ${JSON.stringify(selector)}); e.scrollIntoView({ block: "nearest", behavior: "instant" }); const r = e.getBoundingClientRect(); return [r.x + r.width / 2, r.y + r.height / 2];`);
  const mouse = (type, x, y) => send("Input.dispatchMouseEvent", { type, x, y, button: "left", buttons: type === "mouseReleased" ? 0 : 1, clickCount: 1 });
  const clickAt = async (x, y) => { await mouse("mousePressed", x, y); await mouse("mouseReleased", x, y); };
  const codes = { Enter: 13, Escape: 27, ArrowDown: 40, ArrowUp: 38, k: 75 };
  return {
    errors, send, run, wait, point, mouse, clickAt,
    click: async selector => clickAt(...await point(selector)),
    type: text => send("Input.insertText", { text }),
    async press(key, modifiers = 0) {
      const base = { key, code: key.length === 1 ? `Key${key.toUpperCase()}` : key, windowsVirtualKeyCode: codes[key], modifiers };
      await send("Input.dispatchKeyEvent", { type: key === "Enter" ? "keyDown" : "rawKeyDown", ...base, ...(key === "Enter" ? { text: "\r" } : {}) });
      await send("Input.dispatchKeyEvent", { type: "keyUp", ...base });
    },
    size: (width, height, mobile = false, scale = 1) => Promise.all([send("Emulation.setDeviceMetricsOverride", { width, height, deviceScaleFactor: scale, mobile }), send("Emulation.setTouchEmulationEnabled", { enabled: mobile })]),
    async signIn(client) {
      await send("Network.clearBrowserCookies");
      for (const [name, value] of client?.cookies ?? []) await send("Network.setCookie", { name, value, url: base });
    },
    async open(url) {
      await run(`window.leaving = true`).catch(() => {});
      await send("Page.navigate", { url: base + url });
      await wait(`!window.leaving && document.readyState === "complete" && !document.querySelector("#main[aria-busy]")`);
      // Entrance animations move things about for a moment.
      await sleep(400);
    },
    async stop() {
      await Promise.race([send("Browser.close").catch(() => {}), sleep(2000)]);
      child.kill();
      await exited;
      await rm(profile, { recursive: true, force: true, maxRetries: 10, retryDelay: 200 }).catch(() => {});
    },
  };
}

/** Lists what sticks out of the window sideways, unless something scrolls or clips it. */
export const OVERFLOW = `
  const width = document.documentElement.clientWidth, out = [];
  if (document.documentElement.scrollWidth > width) out.push("the page is " + document.documentElement.scrollWidth + " wide, the window " + width);
  for (const e of document.querySelectorAll("body *")) {
    if (e.closest("svg, .yggdrasil, .visually-hidden, .skip, [inert], [hidden], details:not([open]) > .menu-panel")) continue;
    const r = e.getBoundingClientRect();
    if (!r.width || !r.height || (r.right <= width + 1 && r.left >= -1) || getComputedStyle(e).visibility === "hidden") continue;
    let p = e.parentElement;
    while (p && p !== document.body && !/auto|scroll|hidden|clip/.test(getComputedStyle(p).overflowX)) p = p.parentElement;
    if (!p || p === document.body) out.push(e.tagName + "." + e.className + " spans " + Math.round(r.left) + " to " + Math.round(r.right));
  }
  return out.slice(0, 8);`;
