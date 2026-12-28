// Shared state, server access, dialogs, and DOM patching.
// Markup reaches the page only as Html from html.js, which escapes server data.
import { escape, html } from "./html.js";
import { icon } from "./icons.js";

export const store = { session: null, state: null, loadedAt: 0, avatarVersion: 0 };

export const $ = (selector, root = document) => root.querySelector(selector);
export const esc = escape;
export const enc = encodeURIComponent;
export const fmt = n => n < 1024 ? `${n} B` : n < 1048576 ? `${(n / 1024).toFixed(1)} KB` : n < 1073741824 ? `${(n / 1048576).toFixed(1)} MB` : n < 1099511627776 ? `${(n / 1073741824).toFixed(1)} GB` : `${(n / 1099511627776).toFixed(1)} TB`;
// Formatters are slow to make and some pages show hundreds of times, so they are kept.
const fullDate = new Intl.DateTimeFormat(undefined, { year: "numeric", month: "numeric", day: "numeric", hour: "numeric", minute: "numeric", second: "numeric" });
const relative = new Intl.RelativeTimeFormat(undefined, { numeric: "auto" });
export const date = seconds => fullDate.format(new Date(seconds * 1000));
export const resource = id => store.state?.resources?.find(r => r.id === id);
export const reducedMotion = () => globalThis.matchMedia?.("(prefers-reduced-motion: reduce)").matches ?? true;

const units = [["year", 31536000], ["month", 2592000], ["week", 604800], ["day", 86400], ["hour", 3600], ["minute", 60]];
/** "3 minutes ago", wrapped in <time> with the full date on hover. */
export function ago(seconds) {
  const delta = seconds - Date.now() / 1000;
  let text = "just now";
  for (const [unit, size] of units) {
    if (Math.abs(delta) >= size) {
      text = relative.format(Math.round(delta / size), unit);
      break;
    }
  }
  return html`<time datetime="${new Date(seconds * 1000).toISOString()}" title="${date(seconds)}">${text}</time>`;
}

export async function api(path, body, method = "POST") {
  const options = { method: body === undefined ? "GET" : method, credentials: "same-origin", headers: {} };
  if (body !== undefined) {
    options.headers["x-csrf-token"] = store.session.csrf;
    if (body instanceof FormData || body instanceof Blob) options.body = body;
    else {
      options.headers["content-type"] = "application/json";
      options.body = JSON.stringify(body);
    }
  }
  let response, value;
  try { response = await fetch(path, options); } catch { throw new Error("LOKI can't be reached. Check your connection and try again."); }
  try { value = await response.json(); } catch { throw new Error(`Server returned ${response.status}`); }
  if (!response.ok) throw new Error(value.error || `Request failed (${response.status})`);
  return value;
}
export const act = (action, id = "", data = {}) => api("/api/action", { action, id, data });

export function toast(message, error = false) {
  const box = $("#toast");
  box.innerHTML = String(html`${icon(error ? "alert" : "check")}<span>${message}</span>`);
  box.className = error ? "error" : "";
  box.hidden = false;
  // As a popover it sits above open dialogs. Showing it again puts it over newer ones.
  try { box.hidePopover?.(); box.showPopover?.(); } catch { /* It still shows, under any dialog. */ }
  clearTimeout(toast.timer);
  toast.timer = setTimeout(hideToast, error ? 12000 : 5000);
}
export function hideToast() {
  const box = $("#toast");
  box.hidden = true;
  try { box.hidePopover?.(); } catch { /* Already hidden. */ }
}

/** Copies text. Browsers offer navigator.clipboard only over HTTPS and on localhost. */
export async function copyText(text) {
  if (navigator.clipboard) return navigator.clipboard.writeText(text);
  const box = document.createElement("textarea"), focused = document.activeElement;
  box.value = text;
  box.className = "visually-hidden";
  // Everything outside an open dialog is inert, so the text has to be inside it.
  (document.querySelector("dialog[open]") || document.body).append(box);
  box.select();
  const copied = document.execCommand("copy");
  box.remove();
  focused?.focus?.({ preventScroll: true });
  if (!copied) throw new Error("This browser only allows copying over HTTPS. Select the text to copy it yourself.");
}

/** Opens the dialog with a title and Html body, or replaces what it shows. */
export function modal(title, body) {
  $("#dialog-body").innerHTML = String(html`<h2 id="dialog-title" tabindex="-1">${title}</h2>${body}`);
  const dialog = $("#dialog");
  delete dialog.dataset?.edited;
  if (!dialog.open) dialog.showModal();
  dialog.scrollTop = 0;
  // Start at the first empty box, but not on touch screens, where that opens the keyboard.
  const first = globalThis.matchMedia?.("(pointer: fine)").matches && dialog.querySelector?.("input[required]:not([type=hidden], [type=file])");
  const start = first && !first.value ? first : dialog.querySelector?.("#dialog-title");
  start?.focus({ preventScroll: true });
}
export function close() { $("#dialog").close(); }

/** A styled replacement for window.confirm(). Resolves true only for the confirm button. */
export function confirmDialog({ title, message, confirm = "Confirm", danger = true }) {
  const dialog = $("#confirm");
  $("#confirm-title").textContent = title;
  $("#confirm-message").textContent = message;
  const yes = $("#confirm-yes");
  yes.textContent = confirm;
  yes.className = danger ? "btn btn-danger-solid" : "btn btn-primary";
  dialog.returnValue = "";
  dialog.showModal();
  $("#confirm-no", dialog).focus();
  return new Promise(resolve => dialog.addEventListener("close", () => resolve(dialog.returnValue === "yes"), { once: true }));
}

/**
 * Update `target` to match `html`, keeping nodes that did not change. Unchanged
 * nodes keep focus, scroll position, playing media, and anything typed into them:
 * attribute updates never overwrite a form control the user has edited.
 */
export function morph(target, markup) {
  const next = document.createElement(target.tagName);
  next.innerHTML = String(markup);
  patchChildren(target, next);
}
const keyOf = node => node.nodeType === 1 ? node.dataset.key : undefined;
function patchChildren(from, to) {
  // Items with a data-key are followed when others are added, removed or reordered
  // around them. Everything else is matched by position.
  const after = [...to.childNodes], wanted = new Set(after.map(keyOf)), keyed = new Map();
  for (const old of [...from.childNodes]) {
    const key = keyOf(old);
    if (key === undefined) continue;
    if (wanted.has(key)) keyed.set(key, old);
    else old.remove();
  }
  let next = from.firstChild;
  for (const node of after) {
    const key = keyOf(node);
    let old = key === undefined ? next : keyed.get(key);
    if (key !== undefined) keyed.delete(key);
    else if (old && keyOf(old) !== undefined) old = null;
    if (!old) { from.insertBefore(node, next); continue; }
    if (old !== next) from.insertBefore(old, next);
    next = old.nextSibling;
    if (old.nodeType !== node.nodeType || old.nodeName !== node.nodeName) from.replaceChild(node, old);
    else if (old.nodeType === 1) patchElement(old, node);
    else if (old.nodeValue !== node.nodeValue) old.nodeValue = node.nodeValue;
  }
  while (next) { const extra = next; next = next.nextSibling; extra.remove(); }
}
function patchElement(old, node) {
  // Whether a menu or disclosure is open belongs to the person using it.
  const kept = name => name === "open" && old.nodeName === "DETAILS";
  for (const { name } of [...old.attributes]) if (!node.hasAttribute(name) && !kept(name)) old.removeAttribute(name);
  for (const { name, value } of [...node.attributes]) if (old.getAttribute(name) !== value && !kept(name)) old.setAttribute(name, value);
  patchChildren(old, node);
}
