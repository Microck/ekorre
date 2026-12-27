import type { Reply, SourceView, View } from "../messages.ts";
import { isPort } from "../native/protocol.ts";
import { countryName, isCountryCode } from "../shared/countries.ts";
import { parseList } from "../shared/import.ts";
import type { ParsedRow } from "../shared/import.ts";
import { PROVIDER_PRESETS, readProviderLine, usesPassword, usesPortFor, usesUsername } from "../shared/template.ts";
import type { ProviderAccount, ProviderTemplate } from "../shared/template.ts";
import { SCHEMES } from "../shared/value.ts";
import type { Scheme } from "../shared/value.ts";
import { readTemplate } from "../store.ts";
import { find, icon, make, send, showSquirrel, watchView } from "./page.ts";
import { SORTED_COUNTRIES, describeRow, portNotice, readCountries } from "./text.ts";

const CUSTOM = "custom";

/** Where someone starts when their provider is not in the list. */
const EXAMPLE_TEMPLATE: ProviderTemplate = {
  id: CUSTOM,
  name: "My provider",
  schemes: ["http"],
  rotating: {
    endpoint: "gate.example.com:8000",
    username: "{username}-{country}",
    password: "{password}",
  },
  sticky: null,
  documented_ports: [],
  docs_url: null,
};

function control<T extends Element>(form: HTMLFormElement, name: string, type: new () => T): T {
  const element = form.elements.namedItem(name);
  // oxlint-disable-next-line @nkzw/no-instanceof -- the page and this script share one realm
  if (!(element instanceof type)) {
    throw new TypeError(`the form has no ${name}`);
  }
  return element;
}

/** One segment for each scheme, with the first one chosen. */
function setSchemes(form: HTMLFormElement, schemes: ReadonlyArray<Scheme>): void {
  const segments = schemes.map((value, index) =>
    make(
      "label",
      {},
      make("input", { type: "radio", name: "scheme", value, defaultChecked: index === 0 }),
      value.toUpperCase(),
    ),
  );
  form.querySelector(".segments div")?.replaceChildren(...segments);
}

/** The segments come from `SCHEMES` or from a template that was read. */
function chosenScheme(form: HTMLFormElement): Scheme {
  const chosen = new FormData(form).get("scheme");
  return SCHEMES.find((scheme) => scheme === chosen) ?? "http";
}

/** Shows the result beside the button that caused it. */
function report(element: HTMLElement, text: string, isProblem: boolean): void {
  element.textContent = text;
  element.classList.toggle("problem", isProblem);
}

function reportReply(element: HTMLElement, reply: Reply, success: string): boolean {
  const isProblem = reply.type === "failed";
  report(element, isProblem ? reply.message : success, isProblem);
  return !isProblem;
}

// Saved proxies

const sources = find("#sources", HTMLUListElement);
const webRtc = find("#webrtc", HTMLInputElement);

let shownSources = "";

function show(view: View): void {
  showSquirrel(view.situation);
  showSources(view.sources);
  webRtc.checked = view.blockWebRtc;
  find("#webrtc-problem", HTMLElement).textContent = view.webRtcProblem ?? "";
}

function showSources(saved: ReadonlyArray<SourceView>): void {
  // New rows would take the focus away, so make them only when something in them changed.
  const content = JSON.stringify(saved);
  if (content === shownSources) {
    return;
  }
  shownSources = content;
  const hadFocus = sources.contains(document.activeElement);
  sources.replaceChildren(
    ...(saved.length > 0 ? saved.map(sourceRow) : [make("li", { className: "row" }, "None yet.")]),
  );
  if (hadFocus) {
    find("#sources-title", HTMLElement).focus();
  }
}

function sourceRow(source: SourceView): HTMLElement {
  const { id, label, isAccount, scheme, username, countries, asksForCountry } = source;
  const places = asksForCountry
    ? "Any country"
    : countries.map(countryName).join(", ") || "Country not set";
  const facts = [scheme.toUpperCase(), username, places].filter(Boolean).join(", ");
  const remove = make("button", { type: "button", className: "secondary" }, icon("trash"), "Remove");
  remove.setAttribute("aria-label", `Remove ${label}`);
  remove.addEventListener("click", () => void send({ type: "remove_source", id }));
  return make("li", { className: "row" }, rowText(label, facts, !isAccount), remove);
}

/** A name with a smaller line below it. */
function rowText(name: string, note: string, isEndpoint: boolean): HTMLElement {
  return make(
    "div",
    { className: "lines" },
    make("span", { className: isEndpoint ? "name endpoint" : "name" }, name),
    make("span", { className: "caption" }, note),
  );
}

webRtc.addEventListener("change", () => {
  void send({ type: "block_webrtc", isOn: webRtc.checked });
});

// Import

const importForm = find("#import", HTMLFormElement);
const importText = control(importForm, "text", HTMLTextAreaElement);
const importCountry = control(importForm, "country", HTMLSelectElement);
const importAbout = find("#import-about", HTMLElement);
const importResult = find("#import .result", HTMLElement);
const importButton = find("#import button", HTMLButtonElement);
const preview = find("#preview", HTMLElement);

setSchemes(importForm, SCHEMES);
importCountry.replaceChildren(
  make("option", { value: "" }, "Choose a country"),
  ...SORTED_COUNTRIES.map((code) => make("option", { value: code }, countryName(code))),
);

function showPreview(): void {
  const rows = parseList(importText.value, chosenScheme(importForm));
  const ready = rows.filter(({ outcome }) => outcome.type === "parsed").length;
  const skipped = rows.length - ready;
  preview.hidden = rows.length === 0;
  find("#preview h3", HTMLElement).textContent =
    `${ready} ready${skipped > 0 ? `, ${skipped} skipped` : ""}`;
  find("#preview ul", HTMLElement).replaceChildren(...rows.map(previewRow));
  const proxies = rows.flatMap(({ outcome }) => (outcome.type === "parsed" ? [outcome] : []));
  importAbout.textContent =
    proxies.length > 0 && proxies.every((proxy) => readProviderLine(proxy) !== null)
      ? "Ekorre asks the provider for this country. You can switch to any other later."
      : "Where the proxies are. It does not ask your provider for this country.";
  importButton.textContent = ready > 0 ? `Add ${proxyCount(ready)}` : "Add proxies";
}

function previewRow(row: ParsedRow): HTMLElement {
  const isReady = row.outcome.type === "parsed";
  const { proxy, note } = describeRow(row);
  return make(
    "li",
    { className: `row ${isReady ? "ready" : "skipped"}` },
    icon(isReady ? "check" : "alert"),
    rowText(proxy, note, isReady),
  );
}

function proxyCount(count: number): string {
  return count === 1 ? "1 proxy" : `${count} proxies`;
}

importText.addEventListener("input", showPreview);
find("#import .segments", HTMLElement).addEventListener("change", showPreview);
importForm.addEventListener("submit", (event) => {
  event.preventDefault();
  void saveProxies();
});

async function saveProxies(): Promise<void> {
  const country = importCountry.value;
  const reply = await send({
    type: "add_proxies",
    text: importText.value,
    scheme: chosenScheme(importForm),
    country: isCountryCode(country) ? country : null,
  });
  if (reply.type === "added" && reply.count === 0) {
    report(
      importResult,
      "No new proxies to add. Valid lines are already saved, or fix any skipped lines above.",
      true,
    );
    return;
  }
  const count = reply.type === "added" ? reply.count : 0;
  if (reportReply(importResult, reply, `Added ${proxyCount(count)}.`)) {
    importText.value = "";
    showPreview();
  }
}

// Accounts

const accountForm = find("#account", HTMLFormElement);
const providers = find("#providers", HTMLElement);
const customTemplate = control(accountForm, "template", HTMLTextAreaElement);
const sticky = control(accountForm, "sticky", HTMLInputElement);
const countryField = control(accountForm, "countries", HTMLInputElement);
const usernameField = control(accountForm, "username", HTMLInputElement);
const passwordField = control(accountForm, "password", HTMLInputElement);
const portField = control(accountForm, "port", HTMLInputElement);
const accountResult = find("#account .result", HTMLElement);

find("#providers .group", HTMLElement).replaceChildren(
  ...[...PROVIDER_PRESETS, { id: CUSTOM, name: "Another provider" }].map(({ id: value, name }, index) =>
    make(
      "label",
      { className: "row" },
      name,
      make("input", { type: "radio", name: "provider", value, defaultChecked: index === 0 }),
    ),
  ),
);
customTemplate.value = JSON.stringify(EXAMPLE_TEMPLATE, null, 2);

function isCustom(): boolean {
  return new FormData(accountForm).get("provider") === CUSTOM;
}

function currentTemplate(): ProviderTemplate | null {
  if (!isCustom()) {
    const chosen = new FormData(accountForm).get("provider");
    return PROVIDER_PRESETS.find(({ id }) => id === chosen) ?? null;
  }
  try {
    return readTemplate(JSON.parse(customTemplate.value));
  } catch {
    return null;
  }
}

/** The browser refuses a form with an empty required field, and cannot say so if it is hidden. */
function showField(input: HTMLInputElement, isShown: boolean): void {
  find(`#${input.name}`, HTMLElement).hidden = !isShown;
  input.required = isShown;
}

function showTemplate(): void {
  const template = currentTemplate();
  find("#custom", HTMLElement).hidden = !isCustom();
  find("#ports", HTMLElement).textContent = template ? portNotice(template) : "";
  setSchemes(accountForm, template?.schemes ?? []);
  sticky.disabled = !template?.sticky;
  // While someone types a template it is often not readable, and the fields stay as they were.
  if (template) {
    const session = template.sticky && sticky.checked ? "sticky" : "rotating";
    showField(usernameField, usesUsername(template));
    showField(passwordField, usesPassword(template));
    showField(portField, usesPortFor(template, session));
  }
}

providers.addEventListener("change", showTemplate);
sticky.addEventListener("change", showTemplate);
customTemplate.addEventListener("input", showTemplate);
accountForm.addEventListener("submit", (event) => {
  event.preventDefault();
  void saveAccount();
});

interface Correction {
  readonly field: HTMLElement;
  readonly message: string;
}

/** The account in the form, or what the user has to correct. */
function readAccountForm(): ProviderAccount | Correction {
  const template = currentTemplate();
  if (!template) {
    return {
      field: customTemplate,
      message: "Template must be valid JSON matching the example fields.",
    };
  }
  const read = readCountries(countryField.value);
  if ("unknown" in read) {
    return {
      field: countryField,
      message: `"${read.unknown}" is not a two-letter country code. Use codes like SE, DE.`,
    };
  }
  const session = template.sticky && sticky.checked ? "sticky" : "rotating";
  const port = usesPortFor(template, session) ? Number(portField.value) : null;
  if (port !== null && !isPort(port)) {
    return { field: portField, message: "Port must be a number from 1 to 65535." };
  }
  return {
    template,
    scheme: chosenScheme(accountForm),
    // A hidden field can still hold what the user typed for another provider.
    username: usesUsername(template) ? usernameField.value : "",
    password: usesPassword(template) ? passwordField.value : "",
    port,
    countries: read.countries,
    session: template.sticky && sticky.checked ? "sticky" : "rotating",
  };
}

async function saveAccount(): Promise<void> {
  const account = readAccountForm();
  for (const field of [customTemplate, countryField, portField]) {
    field.ariaInvalid = String("field" in account && account.field === field);
  }
  if ("field" in account) {
    report(accountResult, account.message, true);
    account.field.focus();
    return;
  }
  const reply = await send({ type: "add_account", account });
  if (reportReply(accountResult, reply, `Added ${account.template.name}.`)) {
    accountForm.reset();
    customTemplate.value = JSON.stringify(EXAMPLE_TEMPLATE, null, 2);
    showTemplate();
  }
}

// Backup

const backupResult = find("#backup-result", HTMLElement);
const restoreFile = find("#restore-file", HTMLInputElement);

find("#backup", HTMLButtonElement).addEventListener("click", () => void saveBackup());
find("#restore", HTMLButtonElement).addEventListener("click", () => restoreFile.click());
restoreFile.addEventListener("change", () => void restore());

async function saveBackup(): Promise<void> {
  const reply = await send({ type: "backup" });
  if (reply.type !== "backup") {
    reportReply(backupResult, reply, "");
    return;
  }
  const url = URL.createObjectURL(new Blob([reply.text], { type: "application/json" }));
  make("a", { href: url, download: "ekorre-backup.json" }).click();
  // Keep the blob URL alive long enough for the browser to start the download.
  setTimeout(() => URL.revokeObjectURL(url), 1000);
}

async function restore(): Promise<void> {
  const [file] = restoreFile.files ?? [];
  if (!file) {
    return;
  }
  const reply = await send({ type: "restore", text: await file.text() });
  // The same file can be picked again after a correction.
  restoreFile.value = "";
  reportReply(backupResult, reply, "Restored.");
}

showTemplate();
watchView(show);
