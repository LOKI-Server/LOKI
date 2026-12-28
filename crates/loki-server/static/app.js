// LOKI dashboard entry point. Framework-free ES modules; see lib/ and pages/.
import { $, api, close, hideToast, store } from "./lib/core.js";
import { closeDrawer, setupDrawer } from "./lib/drawer.js";
import { refresh, refreshState, render, setupHistory, showError } from "./lib/router.js";
import { onChange, onClick, onInput, onSubmit } from "./lib/actions.js";
import { setupLive } from "./lib/live.js";
import { setupPalette } from "./lib/palette.js";
import { setupArrange } from "./pages/arrange.js";

// The server embeds the session (and state, when signed in) so the first paint
// needs no request. Visitors without a session fetch one instead.
function boot() {
  const node = document.getElementById("boot");
  if (!node) return;
  try {
    const data = JSON.parse(node.textContent);
    store.session = data.session;
    if (data.state) { store.state = data.state; store.loadedAt = Date.now(); }
  } catch {}
  node.remove();
}

async function start() {
  boot();
  if (!store.session) store.session = await api("/api/session");
  if (store.session.user && !store.state) await refreshState();
  await render();
  setupLive();
}

document.addEventListener("click", onClick);
document.addEventListener("submit", onSubmit);
document.addEventListener("change", onChange);
document.addEventListener("input", onInput);
document.addEventListener("keydown", event => {
  if (event.key !== "Escape") return;
  const menu = document.querySelector("details.menu[open]");
  if (menu) { menu.open = false; menu.querySelector("summary").focus(); }
  closeDrawer();
});
setupHistory();
setupDrawer();
setupPalette();
setupArrange();

const dialog = $("#dialog");
$("#dialog-close").addEventListener("click", close);
// The close event arrives asynchronously; another dialog may already be showing. The
// contents stay until the dialog has faded out, so it doesn't collapse on the way.
dialog.addEventListener("close", async () => {
  for (const media of dialog.querySelectorAll("audio, video")) media.pause();
  await Promise.allSettled((dialog.getAnimations?.() ?? []).map(animation => animation.finished));
  if (!dialog.open) $("#dialog-body").innerHTML = "";
});
// A click outside closes a dialog, unless that would lose something typed or a secret
// that is only shown once. The press must start outside too, not end a text selection there.
let pressedOutside = false;
dialog.addEventListener("pointerdown", event => { pressedOutside = event.target === dialog && outside(event); });
dialog.addEventListener("click", event => {
  if (pressedOutside && event.target === dialog && outside(event) && !dialog.dataset.edited && !dialog.querySelector(".secret, .cropper, [aria-busy=true]")) close();
  pressedOutside = false;
});
function outside({ clientX: x, clientY: y }) {
  const box = dialog.getBoundingClientRect();
  return x < box.left || x > box.right || y < box.top || y > box.bottom;
}
for (const type of ["input", "change"]) dialog.addEventListener(type, () => { dialog.dataset.edited = "true"; });
$("#toast").addEventListener("click", hideToast);

// Coming back to a tab left open for a while shows what is true now.
document.addEventListener("visibilitychange", () => {
  if (!document.hidden && !dialog.open && store.session?.user && store.loadedAt && Date.now() - store.loadedAt > 60000) refresh().catch(() => {});
});
start().catch(showError);
