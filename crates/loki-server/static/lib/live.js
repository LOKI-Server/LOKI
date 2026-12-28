// Keeps the page true while it is open. The server says when what this person can see
// has changed (src/web/live.rs); the page then fetches its state and patches it in.
import { store } from "./core.js";
import { nav, refreshState, render } from "./router.js";

// Pages drawn from the dashboard state. Others, such as a file listing or a settings
// form, are left alone; only the numbers in the navigation follow.
const LIVE = ["/", "/apps", "/shares", "/routes", "/sync", "/accounts"];
const FIRST_RETRY = 3000, LAST_RETRY = 60000;

let source = null, retry = 0, wait = FIRST_RETRY;
let latest = "", working = false, owed = false;

const current = () => !latest || latest === store.state?.rev;
const dialogOpen = () => !!document.querySelector("dialog[open]");

function draw() {
  // Moving things about behind a dialog would only distract; it is done on closing.
  if (dialogOpen()) { owed = true; nav(); return; }
  owed = false;
  if (LIVE.includes(location.pathname)) return render({ keep: true });
  nav();
}

async function catchUp() {
  if (working || current()) return;
  working = true;
  const wanted = latest;
  try {
    await refreshState();
    await draw();
  } catch { /* The next event, or connecting again, makes up for it. */ }
  working = false;
  // Something else changed in the meantime.
  if (latest !== wanted) catchUp();
}

function connect() {
  clearTimeout(retry);
  if (source || document.hidden || store.session?.user?.status !== "approved" || !globalThis.EventSource) return;
  source = new EventSource("/api/events");
  source.addEventListener("state", event => {
    wait = FIRST_RETRY;
    latest = event.data;
    catchUp();
  });
  // Signed out elsewhere. The next click says so, without throwing away what is on the page.
  source.addEventListener("ended", disconnect);
  source.addEventListener("error", () => {
    // Browsers come back by themselves after a dropped connection, but not after a refusal.
    if (source?.readyState !== EventSource.CLOSED) return;
    disconnect();
    retry = setTimeout(connect, wait);
    wait = Math.min(LAST_RETRY, wait * 2);
  });
}
function disconnect() {
  clearTimeout(retry);
  source?.close();
  source = null;
}

/** Follows changes while the tab is visible. Browsers allow few connections per server. */
export function setupLive() {
  document.addEventListener("visibilitychange", () => document.hidden ? disconnect() : connect());
  // Closing a dialog shows what it was hiding.
  for (const dialog of document.querySelectorAll("dialog")) dialog.addEventListener("close", () => { if (owed && !dialogOpen()) Promise.resolve(draw()).catch(() => {}); });
  addEventListener("pagehide", disconnect);
  addEventListener("pageshow", event => { if (event.persisted) connect(); });
  connect();
}
