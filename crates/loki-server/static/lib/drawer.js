// On phones the sidebar is a drawer, opened from the tab bar at the bottom. On wider
// screens it is always there, and none of this runs. style.css uses the same width.
import { $ } from "./core.js";

const PHONE = "(max-width: 760px)";
let opener = null;

export const drawerOpen = () => document.body.classList.contains("drawer-open");

// While the drawer is open, the page behind it can't be reached or scrolled.
function set(open) {
  document.body.classList.toggle("drawer-open", open);
  $("#workspace").inert = open;
  $("#tabbar").inert = open;
}

export function openDrawer() {
  if (drawerOpen() || !matchMedia(PHONE).matches) return;
  opener = document.activeElement;
  set(true);
  ($("#navigation a.active") || $("#navigation a"))?.focus({ preventScroll: true });
}

export function closeDrawer() {
  if (!drawerOpen()) return;
  set(false);
  opener?.focus?.({ preventScroll: true });
  opener = null;
}

/** Closes the drawer on Escape, on a swipe to the left, and when the window grows. */
export function setupDrawer() {
  matchMedia(PHONE).addEventListener("change", closeDrawer);
  let start = null;
  const sidebar = $("#sidebar");
  sidebar.addEventListener("touchstart", event => { start = event.touches.length === 1 ? event.touches[0] : null; }, { passive: true });
  sidebar.addEventListener("touchend", event => {
    if (!start) return;
    const end = event.changedTouches[0], dx = end.clientX - start.clientX, dy = end.clientY - start.clientY;
    if (dx < -50 && Math.abs(dx) > Math.abs(dy) * 1.5) closeDrawer();
    start = null;
  }, { passive: true });
}
