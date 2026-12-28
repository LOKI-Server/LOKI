// Client-side navigation. Pages render from the state already in memory, so moving
// between them needs no request; stale state is refreshed afterwards and patched in.
import { $, api, enc, morph, reducedMotion, store } from "./core.js";
import { closeDrawer } from "./drawer.js";
import { html } from "./html.js";
import { icon } from "./icons.js";
import { Badge, Button, Card, IconButton, LinkButton, PageHeader, Skeleton } from "./ui.js";
import { authPage, signOutPage } from "../pages/auth.js";
import { appsPage, overview, routesPage, sharesPage } from "../pages/services.js";
import { accountsPage, activityPage, avatar } from "../pages/people.js";
import { accountPage, exportPage, settingsPage, pairPage, vcsCredentialsPage } from "../pages/account.js";
import { browse } from "../pages/files.js";
import { marketplacePage } from "../pages/marketplace.js";
import { folderPage, syncPage } from "../pages/sync.js";
import { vaultPage } from "../pages/vault.js";
import { vcsPage, vcsRepo, vcsItem } from "../pages/vcs.js";

const memberPages = { "/": overview, "/apps": appsPage, "/shares": sharesPage, "/sync": syncPage, "/pair": pairPage, "/account": accountPage, "/account/export": exportPage, "/account/vcs-credentials": vcsCredentialsPage, "/repositories": vcsPage, "/vault": vaultPage };
const ownerPages = { "/apps/browse": marketplacePage, "/routes": routesPage, "/accounts": accountsPage, "/activity": activityPage, "/settings": settingsPage };
const STALE_MS = 15000;

let asked = 0, answered = 0;
export async function refreshState({ session = false } = {}) {
  const turn = ++asked;
  const [nextSession, state] = await Promise.all([session ? api("/api/session") : store.session, api("/api/state")]);
  // An answer that was overtaken by a later one is out of date.
  if (turn < answered) return;
  answered = turn;
  store.session = nextSession;
  store.state = state;
  store.loadedAt = Date.now();
}

function browseParams() {
  const query = new URLSearchParams(location.search);
  return { path: query.get("path") || "", page: Number(query.get("page")) || 0, sort: query.get("sort") || "name", deleted: query.get("deleted") === "1" };
}

async function resolve() {
  const { session } = store, page = location.pathname;
  if (session.setup) return authPage("setup");
  if (page === "/reset") return authPage("reset");
  if (page === "/sign-out") return signOutPage();
  if (!session.user) {
    if (page.startsWith("/shares/")) {
      const id = decodeURIComponent(page.split("/")[2]);
      try {
        const share = await api(`/api/shares/${enc(id)}/info`);
        store.state = { resources: [share] };
        return await browse(id, browseParams());
      } catch {}
    }
    return authPage(page === "/register" ? "register" : "login");
  }
  if (!store.state) await refreshState();
  if (session.user.status !== "approved") return html`${PageHeader({ title: "Your account is waiting", description: "The server owner will review your account request.", realm: "waiting" })}${Card({ className: "narrow", body: html`<p>Status: ${Badge(session.user.status, "warn")}</p>${Button({ label: "Sign out", action: "logout", icon: "logout" })}` })}`;
  if (page.startsWith("/shares/")) return browse(decodeURIComponent(page.split("/")[2]), browseParams());
  if (page.startsWith("/sync/")) return folderPage(decodeURIComponent(page.split("/")[2]), browseParams());
  const repo = /^\/repositories\/([^/]+)(?:\/items\/([^/]+))?$/.exec(page);
  if (repo) return repo[2] ? vcsItem(decodeURIComponent(repo[1]), decodeURIComponent(repo[2])) : vcsRepo(decodeURIComponent(repo[1]));
  const view = memberPages[page] || (session.user.owner && ownerPages[page]) || overview;
  return view();
}

export function nav() {
  const { session, state } = store, user = session.user;
  const here = location.pathname;
  const link = (path, label, iconName, badge = 0) => {
    const active = path === "/" ? here === "/" : here === path || here.startsWith(`${path}/`);
    return html`<a href="${path}"${active ? html` class="active" aria-current="page"` : ""}>${icon(iconName)}<span>${label}</span>${badge ? html`<span class="nav-badge" aria-label="${badge} waiting">${badge}</span>` : ""}</a>`;
  };
  const section = (label, links) => html`<div class="nav-section"><span class="section-label">${label}</span>${links}</div>`;
  let links = "", tabs = "";
  if (user && user.status === "approved") {
    const conflicts = state?.sync ? state.sync.folders.reduce((n, f) => n + f.conflicts, 0) : 0;
    const pending = state?.users?.filter(u => u.status === "pending").length || 0;
    links = html`${section("Your universe", [link("/", "Overview", "home"), link("/apps", "Applications", "apps"), link("/shares", "File shares", "folder"), link("/repositories", "Repositories", "repo", state?.transfers_waiting || 0), state?.sync ? link("/sync", "Save sync", "sync", conflicts) : "", link("/vault", "Key vault", "key")])}${user.owner ? section("Server", [link("/routes", "Routes & services", "route"), link("/accounts", "People & groups", "people", pending), link("/activity", "Activity", "activity"), link("/settings", "Server settings", "settings")]) : ""}${section("You", [link("/account", "My account", "user"), html`<button type="button" class="nav-sign-out" data-action="logout">${icon("logout")}<span>Sign out</span></button>`])}`;
    // Phones get the places people go most at the bottom, and the rest in the drawer.
    const waiting = conflicts + pending;
    tabs = html`${link("/", "Overview", "home")}${link("/apps", "Apps", "apps")}${link("/shares", "Files", "folder")}${link("/repositories", "Repos", "repo", state?.transfers_waiting || 0)}<button type="button" data-action="nav-open" aria-controls="sidebar">${icon("menu")}<span>Menu</span>${waiting ? html`<span class="nav-badge" aria-label="${waiting} waiting">${waiting}</span>` : ""}</button>`;
  }
  document.body.classList.toggle("guest", !links);
  morph($("#navigation"), links);
  morph($("#tabbar"), tabs);
  $("#server-name").innerHTML = String(html`<span class="status-dot"></span>${session.name || "LOKI Server"}`);
  // The tab is named after the server, and follows a rename without a reload.
  document.title = session.name?.trim() || "LOKI";
  morph($("#identity"), user ? html`<a class="account" href="/account">${avatar(user)}<span class="username">${user.display_name || user.username}</span>${user.owner ? Badge("Owner") : ""}</a>${IconButton({ icon: "logout", label: "Sign out", action: "logout" })}` : $("#main .auth-card") ? "" : LinkButton({ label: "Sign in", href: "/login", size: "sm" }));
}

export function showError(error) {
  $("#main").innerHTML = String(PageHeader({ title: "The branch is out of reach.", description: error.message, actions: Button({ label: "Try again", action: "reload", kind: "primary", icon: "refresh" }), realm: "lost" }));
  $("#main").removeAttribute("aria-busy");
}

/** Marks the section of a long page being read in the page's own navigation. */
let sections = null;
function watchSections() {
  sections?.disconnect();
  sections = null;
  const links = [...document.querySelectorAll(".settings-nav a")];
  if (!links.length || !globalThis.IntersectionObserver) return;
  const visible = new Set();
  sections = new IntersectionObserver(entries => {
    for (const { target, isIntersecting } of entries) visible[isIntersecting ? "add" : "delete"](target.id);
    const current = links.find(a => visible.has(a.hash.slice(1)));
    if (!current) return;
    for (const a of links) {
      a.classList.toggle("active", a === current);
      if (a === current) a.setAttribute("aria-current", "true"); else a.removeAttribute("aria-current");
    }
    // Where the links are a sideways strip, keep the current one in sight.
    const strip = current.parentElement;
    if (strip.scrollWidth > strip.clientWidth) strip.scrollTo({ left: current.offsetLeft - strip.offsetLeft - 16, behavior: reducedMotion() ? "auto" : "smooth" });
  }, { rootMargin: "-90px 0px -55% 0px" });
  for (const a of links) { const section = document.getElementById(a.hash.slice(1)); if (section) sections.observe(section); }
}

// Back and Forward return to where each page was scrolled. The browser can't do this
// itself, because it tries before the page has been drawn.
const scrolls = new Map();
let entry = 0, shown = "";
const address = () => location.pathname + location.search;
function goTo(position) {
  if (position !== undefined) return scrollTo({ top: position, behavior: "instant" });
  const target = location.hash && document.getElementById(decodeURIComponent(location.hash.slice(1)));
  if (target) target.scrollIntoView();
  else scrollTo({ top: 0, behavior: "instant" });
}
export function setupHistory() {
  history.scrollRestoration = "manual";
  history.replaceState({ entry }, "");
  addEventListener("popstate", async event => {
    scrolls.set(entry, scrollY);
    const known = event.state?.entry;
    entry = known ?? Date.now();
    if (known === undefined) history.replaceState({ entry }, "");
    // A jump within the page: drawing it again would lose anything typed into it.
    if (address() === shown) { if (known !== undefined) goTo(scrolls.get(known)); return; }
    closeDrawer();
    await render({ transition: true, position: scrolls.get(known) });
  });
}

let renderToken = 0, drawing = 0;
/**
 * Draw the page for the current URL. `keep` patches the existing page in place
 * (for refreshes); otherwise the page is replaced, with a view transition when asked.
 */
export async function render({ transition = false, keep = false, position } = {}) {
  const token = ++renderToken, main = $("#main");
  // A refresh that overtakes a page still being drawn has to finish drawing it.
  if (drawing) keep = false;
  if (!keep) drawing = token;
  // A page that takes a moment shows a line at the top; a slow one, placeholders.
  const progress = $("#progress");
  const line = keep ? 0 : setTimeout(() => progress.classList.add("on"), 100);
  const placeholder = keep ? 0 : setTimeout(() => {
    if (token !== renderToken) return;
    main.setAttribute("aria-busy", "true");
    main.innerHTML = String(Skeleton());
    shown = "";
  }, 450);
  let page;
  try { page = await resolve(); }
  catch (error) {
    if (token !== renderToken) return;
    drawing = 0;
    if (keep) throw error;
    showError(error);
    shown = "";
    if (store.session) nav();
    return;
  } finally {
    clearTimeout(line);
    clearTimeout(placeholder);
    if (token === renderToken) progress.classList.remove("on");
  }
  if (token !== renderToken) return;
  const apply = () => {
    if (token !== renderToken) return;
    if (keep) morph(main, page);
    else main.innerHTML = String(page);
    main.removeAttribute("aria-busy");
    shown = address();
    nav();
    if (!keep) {
      drawing = 0;
      goTo(position);
      main.focus({ preventScroll: true });
    }
    watchSections();
  };
  let applied = false;
  const once = () => { if (!applied) { applied = true; apply(); } };
  if (transition && document.startViewTransition && !reducedMotion() && document.visibilityState === "visible") {
    // The animation is a nicety. Browsers may skip or abort it (background tab,
    // rapid clicks), so the page is updated regardless after a short wait.
    const view = document.startViewTransition(once);
    view.ready.catch(() => {});
    view.finished.catch(() => {});
    await Promise.race([view.updateCallbackDone.catch(() => {}), new Promise(done => setTimeout(done, 250))]);
  }
  once();
}

/** Fetch fresh state and patch it into the current page without losing scroll or input. */
export async function refresh({ session = false } = {}) {
  if (store.session?.user) await refreshState({ session });
  await render({ keep: true });
}

export async function navigate(url, { replace = false } = {}) {
  const target = new URL(url, location.href);
  if (target.pathname + target.search !== address()) {
    scrolls.set(entry, scrollY);
    if (!replace) entry = Date.now();
    history[replace ? "replaceState" : "pushState"]({ entry }, "", target.pathname + target.search + target.hash);
  }
  await render({ transition: true });
  if (store.session?.user && Date.now() - store.loadedAt > STALE_MS) await refresh();
}

/** Links that stay inside the dashboard. Everything else is left to the browser. */
export function routable(link, event) {
  if (event.defaultPrevented || event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return false;
  if ((link.target && link.target !== "_self") || link.hasAttribute("download")) return false;
  const url = new URL(link.href, location.href);
  if (url.origin !== location.origin) return false;
  // Jumps within the page are left to the browser.
  if (url.hash && url.pathname === location.pathname && url.search === location.search) return false;
  return !/^\/(api|oidc|avatars|assets|gateway|_loki|\.well-known|sync\/v1)(\/|$)/.test(url.pathname);
}
