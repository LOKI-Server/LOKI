// Choosing what sits first on the Overview, and in which order. Rows are dragged by
// their handle, or moved with the arrow buttons, which also work from a keyboard.
import { $, modal, store } from "../lib/core.js";
import { html } from "../lib/html.js";
import { icon } from "../lib/icons.js";
import { Form, FormFooter, IconButton, Submit } from "../lib/ui.js";
import { launchable, pinned, resourceIcon } from "./services.js";

const row = r => html`<li class="arrange-row${` kind-${r.kind}`}" data-pin="${r.id}"><span class="arrange-grip" aria-hidden="true">${icon("grip")}</span><span class="${r.icon ? "tile-icon has-picture" : "tile-icon"}" aria-hidden="true">${resourceIcon(r)}</span><span class="arrange-name">${r.name}</span><span class="arrange-move">${IconButton({ icon: "up", label: `Move ${r.name} up`, action: "pin-up", size: "sm" })}${IconButton({ icon: "arrow-down", label: `Move ${r.name} down`, action: "pin-down", size: "sm" })}</span>${IconButton({ icon: "pin", label: `Pin or unpin ${r.name}`, action: "pin-toggle", size: "sm", className: "arrange-pin" })}</li>`;

export function arrangeDialog() {
  const first = pinned(store.state), rest = launchable(store.state).filter(r => !first.includes(r));
  modal("Arrange your Overview", html`<p>Pinned things come first, in this order. Only you see this.</p>${Form({ name: "pins", body: html`<h3 class="arrange-title">Pinned</h3><ol class="arrange" id="arrange-pinned" data-empty="Nothing pinned yet.">${first.map(row)}</ol><h3 class="arrange-title">Everything else</h3><ul class="arrange" id="arrange-rest" data-empty="Everything is pinned.">${rest.map(row)}</ul>${FormFooter(Submit({ label: "Save" }))}` })}`);
}

/** The order to save. */
export const arrangedPins = form => [...form.querySelectorAll("#arrange-pinned [data-pin]")].map(item => item.dataset.pin);

// A click beside the dialog must not throw the new order away.
const touched = () => { $("#dialog").dataset.edited = "true"; };

export function movePin(button, action) {
  const item = button.closest("[data-pin]");
  if (action === "pin-toggle") $(item.parentElement.id === "arrange-pinned" ? "#arrange-rest" : "#arrange-pinned").append(item);
  else if (action === "pin-up") item.previousElementSibling?.before(item);
  else item.nextElementSibling?.after(item);
  touched();
  item.scrollIntoView({ block: "nearest" });
  button.focus();
}

/** Dragging, for a mouse, a finger or a pen. */
export function setupArrange() {
  let item = null;
  document.addEventListener("pointerdown", event => {
    const grip = event.button === 0 && event.target.closest?.("#arrange-pinned .arrange-grip");
    if (!grip) return;
    event.preventDefault();
    item = grip.closest("[data-pin]");
    item.classList.add("dragging");
    grip.setPointerCapture(event.pointerId);
  });
  document.addEventListener("pointermove", event => {
    if (!item) return;
    const others = [...item.parentElement.children].filter(other => other !== item);
    const after = others.find(other => { const box = other.getBoundingClientRect(); return event.clientY < box.top + box.height / 2; }) ?? null;
    if (after === item.nextElementSibling) return;
    item.parentElement.insertBefore(item, after);
    touched();
  });
  const drop = () => { item?.classList.remove("dragging"); item = null; };
  document.addEventListener("pointerup", drop);
  document.addEventListener("pointercancel", drop);
}
