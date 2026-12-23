// The key vault: a person's own passwords, access tokens and key files. The list
// has names only; a value is fetched when someone copies or opens that entry.
import { ago, api, enc, fmt, modal, toast } from "../lib/core.js";
import { attrs, html, plural } from "../lib/html.js";
import { Button, Card, DialogSection, EmptyState, Field, Form, FormFooter, IconButton, IconLink, List, PageHeader, Row, Submit, TextArea, Toolbar } from "../lib/ui.js";

const entryUrl = id => `/api/vault/entries/${enc(id)}`;
const fileUrl = (id, file) => `${entryUrl(id)}/files/${enc(file)}`;

let query = "";
// The entry shown in the dialog, to tell what a save changes.
let opened = null;

const searchText = entry => [entry.name, ...entry.files.map(f => f.name)].join(" ").toLowerCase();

/** Hides the entries that do not match what is typed. */
export function searchVault(input) {
  query = input.value.trim().toLowerCase();
  const rows = [...document.querySelectorAll(".vault-entry")];
  for (const row of rows) row.hidden = !row.dataset.search.includes(query);
  document.getElementById("vault-none").hidden = rows.some(row => !row.hidden);
}

export async function vaultPage() {
  const { entries } = await api("/api/vault/entries");
  const add = Button({ label: "Add entry", action: "vault-new", icon: "plus", kind: "primary" });
  const header = PageHeader({ title: "Key vault", description: "Passwords, access tokens and key files, private to your account.", actions: entries.length ? add : "", realm: "vault" });
  if (!entries.length) return html`${header}${EmptyState({ title: "Your vault is empty.", text: "Add a name and a value, such as an access token. You can attach files too, like a keystore next to its password.", action: add })}`;
  const shown = entry => searchText(entry).includes(query);
  const rows = entries.map(entry => Row({
    key: entry.id, icon: "key", tone: "gold", className: "vault-entry", title: entry.name,
    attrs: { "data-search": searchText(entry), hidden: !shown(entry) },
    meta: html`<span>Updated ${ago(entry.updated)}</span>${entry.files.length ? html`<span>${plural(entry.files.length, "file")}: ${entry.files.map(f => f.name).join(", ")}</span>` : ""}`,
    actions: [
      Button({ label: "Copy", ariaLabel: `Copy the value of ${entry.name}`, action: "vault-copy", id: entry.id, icon: "copy", size: "sm" }),
      Button({ label: "Open", ariaLabel: `Open ${entry.name}`, action: "vault-open", id: entry.id, size: "sm", kind: "ghost" }),
    ],
  }));
  const search = html`<input type="search" class="search-input" data-vault-search placeholder="Search names and files" aria-label="Search the key vault" autocomplete="off" value="${query}">`;
  return html`${header}${Toolbar({ start: search, end: html`<span class="muted">${plural(entries.length, "entry", "entries")}</span>` })}${Card({ flush: true, body: List(rows) })}<p id="vault-none" class="help"${entries.some(shown) ? html` hidden` : ""}>Nothing matches your search.</p>`;
}

// The browser drops one line break after <textarea>, so one is added for it.
const valueField = value => TextArea({ name: "value", label: "Value", value: `\n${value}`, rows: 5, mono: true, attrs: { autocomplete: "off", autocapitalize: "off", autocorrect: "off" } });
const nameField = value => Field({ name: "name", label: "Name", value, required: true, maxlength: 200, autocomplete: "off", placeholder: "GitHub access token" });
const filePicker = () => html`<div class="field"><label for="vault-files">Attach files</label><input${attrs({ id: "vault-files", type: "file", multiple: true })}><p class="help">Up to 5 MB each. A file with the same name is replaced.</p></div>`;

export function vaultNew() {
  opened = null;
  modal("Add to the key vault", Form({ name: "vault-entry", body: html`${nameField("")}${valueField("")}${filePicker()}${FormFooter(Submit({ label: "Add entry" }))}` }));
}

export async function vaultOpen(id) {
  const entry = opened = await api(entryUrl(id));
  const files = entry.files.map(f => Row({
    key: f.id, icon: "file", title: f.name, meta: fmt(f.size),
    actions: [IconLink({ icon: "download", label: `Download ${f.name}`, href: fileUrl(id, f.id), download: true, size: "sm" }), IconButton({ icon: "trash", label: `Remove ${f.name}`, action: "vault-file-remove", id, data: { file: f.id, name: f.name }, size: "sm" })],
  }));
  modal("Key vault entry", Form({ name: "vault-entry", id, body: html`${nameField(entry.name)}${valueField(entry.value)}${files.length ? DialogSection("Files", List(files, { className: "list-boxed" })) : ""}${filePicker()}${FormFooter([Button({ label: "Delete", action: "vault-delete", id, data: { name: entry.name }, kind: "danger", icon: "trash" }), html`<span class="btn-group">${Button({ label: "Copy value", action: "vault-copy", id, icon: "copy" })}${Submit({ label: "Save" })}</span>`], { align: "between" })}` }));
}

/** Saves the dialog. Returns a message, having sent only what changed. */
export async function vaultSave(id, data, files) {
  if (id) {
    const change = {};
    if (data.name !== opened.name) change.name = data.name;
    // A text box turns Windows line breaks into plain ones; that alone is no edit.
    if (data.value !== opened.value.replace(/\r\n?/g, "\n")) change.value = data.value;
    if (Object.keys(change).length) await api(entryUrl(id), change, "PUT");
  }
  const entry = id || (await api("/api/vault/entries", { name: data.name, value: data.value })).id;
  try {
    for (const file of files) await api(`${entryUrl(entry)}/files?name=${enc(file.name)}`, file);
  } catch (error) {
    // The entry itself is saved by now, so carry on from there.
    await vaultOpen(entry);
    throw new Error(`The entry is saved, but a file was not attached. ${error.message}`);
  }
  return id ? "Entry saved." : "Added to your key vault.";
}

export async function vaultCopy(id) {
  const value = api(entryUrl(id)).then(entry => entry.value);
  if (!navigator.clipboard) {
    await vaultOpen(id);
    return toast("Browsers only allow copying over HTTPS. Select the value to copy it yourself.", true);
  }
  // Safari only allows a copy that starts with the click, before the value arrives.
  const copied = globalThis.ClipboardItem
    ? navigator.clipboard.write([new ClipboardItem({ "text/plain": value.then(text => new Blob([text], { type: "text/plain" })) })])
    : value.then(text => navigator.clipboard.writeText(text));
  const [text] = await Promise.all([value, copied]);
  toast(text ? "Value copied to the clipboard." : "This entry has no value to copy.", !text);
}

export const vaultDelete = id => api(entryUrl(id), {}, "DELETE");
export const vaultFileRemove = (id, file) => api(fileUrl(id, file), {}, "DELETE");
