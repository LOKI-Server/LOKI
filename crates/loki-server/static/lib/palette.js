// Search: Ctrl+K, or the button in the top bar. Everything it lists is something this
// person can already open, taken from the dashboard state and their repository list.
import { $, api, enc, store } from "./core.js";
import { closeDrawer } from "./drawer.js";
import { attrs, html } from "./html.js";
import { icon } from "./icons.js";
import { opener, pinned, resourceIcon } from "../pages/services.js";

const SHOWN = 30;
const kinds = { app: "App", route: "Service", share: "File share" };

const page = (name, href, iconName, words = "", kind = "Page") => ({ name, href, icon: iconName, words, kind });
const command = (name, action, iconName, words = "", id) => ({ name, action, id, icon: iconName, words, kind: "Action" });
const setting = (name, section, words) => page(name, `/settings#${section}`, "settings", words, "Setting");

/** Everything that can be found, most useful first. */
export function entries({ session, state }, repositories = []) {
  const owner = session.user.owner, all = [];
  const resources = state.resources.filter(r => kinds[r.kind]), first = pinned(state);
  for (const r of [...first, ...resources.filter(r => !first.includes(r))]) {
    const open = opener(r), words = [r.hostname, r.manifest?.description].filter(Boolean).join(" ");
    const entry = { name: r.name, words, kind: kinds[r.kind], picture: resourceIcon(r) };
    if (open.href) all.push({ ...entry, href: open.href, external: open.external });
    else if (open.action) all.push({ ...entry, action: open.action, id: r.id });
    else if (owner) all.push({ ...entry, action: `${r.kind}-manage`, id: r.id });
  }
  for (const r of repositories) all.push(page(r.name, `/repositories/${enc(r.id)}`, "repo", r.owner_name || "", "Repository"));
  for (const f of state.sync?.folders ?? []) all.push(page(f.name, `/sync/${enc(f.id)}`, "sync", "saves", "Sync folder"));
  if (owner) {
    for (const u of state.users ?? []) all.push({ name: u.display_name || u.username, words: `${u.username} ${u.email || ""}`, icon: "user", kind: "Person", action: "user-manage", id: u.id });
    for (const g of state.groups ?? []) all.push({ name: g.name, words: "", icon: "people", kind: "Group", action: "group-manage", id: g.id });
  }
  all.push(page("Overview", "/", "home", "home start"), page("Applications", "/apps", "apps"), page("File shares", "/shares", "folder", "files folders"), page("Repositories", "/repositories", "repo", "skald code"));
  if (state.sync) all.push(page("Save sync", "/sync", "sync", "games saves"));
  all.push(page("Key vault", "/vault", "key", "passwords secrets tokens"), page("My account", "/account", "user", "profile name picture email bio"), page("Security", "/account?tab=security", "shield", "password two-factor 2fa mfa sessions"), page("Devices", "/account?tab=devices", "server", "paired clients"), page("Skald tokens", "/account?tab=tokens", "key", "credentials repositories"), page("Export my data", "/account/export", "download"), page("Sign in a device", "/pair", "server", "pair code"));
  if (owner) {
    all.push(page("Browse apps", "/apps/browse", "apps", "install registry store"), page("Routes & services", "/routes", "route", "hostnames upstream proxy"), page("People & groups", "/accounts", "people", "users members accounts"), page("Activity", "/activity", "activity", "audit log history"), page("Server settings", "/settings", "settings"));
    all.push(setting("Server name", "general", "title"), setting("Public address", "general", "url canonical domain"), setting("Account registration", "general", "sign up join approval"), setting("Start with this computer", "general", "startup boot"), setting("Built-in features", "features", "sync repositories limits quota storage"), setting("App registry", "registry", "address"), setting("Reverse proxy", "caddy", "caddy https certificates"), setting("Backups", "backups", "restore snapshot"), setting("Data & diagnostics", "data", "move folder database"));
    all.push(command("Add a route", "route-new", "plus", "service connect new"), command("Share a folder", "share-new", "plus", "files new"), command("Create an account", "user-new", "plus", "person member invite new"), command("Create a group", "group-new", "plus", "new"), command("Create a backup", "backup", "archive"), command("Run diagnostics", "diagnostics", "activity", "dns check"));
  }
  all.push(command("Arrange your Overview", "arrange", "pin", "pins order favourites favorites"), command("Sign out", "logout", "logout", "log out leave"));
  return all;
}

// Lower is better; null is no match. Every word typed has to be found somewhere.
function score(entry, words) {
  const name = entry.name.toLowerCase(), rest = `${entry.words} ${entry.kind}`.toLowerCase();
  let total = 0;
  for (const word of words) {
    if (name.startsWith(word)) total += 0;
    else if (new RegExp(`(^|[^\\p{L}\\p{N}])${word.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}`, "u").test(name)) total += 1;
    else if (name.includes(word)) total += 2;
    else if (rest.includes(word)) total += 4;
    else return null;
  }
  return total;
}
export function find(all, query) {
  const words = query.toLowerCase().split(/\s+/).filter(Boolean);
  if (!words.length) return all.slice(0, SHOWN);
  return all.map((entry, i) => ({ entry, i, score: score(entry, words) }))
    .filter(match => match.score !== null)
    .sort((a, b) => a.score - b.score || a.i - b.i)
    .slice(0, SHOWN).map(match => match.entry);
}

function option(entry, i) {
  const inside = html`<span class="palette-icon" aria-hidden="true">${entry.picture ?? icon(entry.icon)}</span><span class="palette-name">${entry.name}</span><span class="palette-kind">${entry.kind}</span>`;
  const shared = { id: `palette-${i}`, class: "palette-option", role: "option", tabindex: "-1", "aria-selected": "false" };
  return entry.href
    ? html`<a${attrs({ ...shared, href: entry.href, target: entry.external ? "_blank" : null, rel: entry.external ? "noopener noreferrer" : null })}>${inside}</a>`
    : html`<button${attrs({ ...shared, type: "button", "data-action": entry.action, "data-id": entry.id })}>${inside}</button>`;
}

let all = [], selected = 0, opening = 0;
const options = () => [...$("#palette-results").children].filter(node => node.role === "option" || node.getAttribute("role") === "option");
function select(index, scroll = true) {
  const list = options();
  selected = list.length ? (index + list.length) % list.length : 0;
  list.forEach((node, i) => node.setAttribute("aria-selected", String(i === selected)));
  const node = list[selected];
  if (node) $("#palette-input").setAttribute("aria-activedescendant", node.id);
  else $("#palette-input").removeAttribute("aria-activedescendant");
  if (scroll) node?.scrollIntoView({ block: "nearest" });
}
function draw(keep = 0) {
  const query = $("#palette-input").value, found = find(all, query);
  $("#palette-results").innerHTML = String(found.length ? html`${found.map(option)}` : html`<p class="palette-none">Nothing called “${query.trim()}”.</p>`);
  select(keep);
}

export async function openPalette() {
  const dialog = $("#palette");
  if (dialog.open || document.body.classList.contains("guest") || !store.state || document.querySelector("dialog[open]")) return;
  closeDrawer();
  $("#palette-input").value = "";
  all = entries(store);
  dialog.showModal();
  $("#palette-input").focus();
  draw();
  const token = ++opening;
  // Repositories are not part of the dashboard state, so they join a moment later.
  try {
    const { repositories } = await api("/api/repos");
    if (token !== opening || !dialog.open) return;
    all = entries(store, repositories);
    draw(selected);
  } catch { /* Everything else can still be found. */ }
}

export function setupPalette() {
  const dialog = $("#palette"), input = $("#palette-input"), results = $("#palette-results");
  if (/Mac|iPhone|iPad/.test(navigator.platform)) $("#search-open kbd").textContent = "⌘K";
  document.addEventListener("keydown", event => {
    if ((event.ctrlKey || event.metaKey) && !event.altKey && !event.shiftKey && event.key.toLowerCase() === "k") {
      if (document.body.classList.contains("guest")) return;
      event.preventDefault();
      if (dialog.open) dialog.close(); else openPalette();
    }
  });
  input.addEventListener("input", () => draw());
  input.addEventListener("keydown", event => {
    if (event.isComposing) return;
    if (event.key === "ArrowDown") select(selected + 1);
    else if (event.key === "ArrowUp") select(selected - 1);
    else if (event.key === "Enter") options()[selected]?.click();
    else return;
    event.preventDefault();
  });
  results.addEventListener("pointermove", event => {
    const index = options().indexOf(event.target.closest("[role=option]"));
    if (index >= 0 && index !== selected) select(index, false);
  });
  // Runs before the page's own click handling, which then opens what was chosen.
  dialog.addEventListener("click", event => {
    if (event.target === dialog || event.target.closest("[role=option], [data-palette-close]")) dialog.close();
  });
}
