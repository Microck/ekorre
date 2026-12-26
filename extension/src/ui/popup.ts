import type { Command, View } from "../messages.ts";
import { isSameChoice } from "../route.ts";
import type { Choice } from "../route.ts";
import type { CountryCode } from "../shared/countries.ts";
import { find, icon, make, send, showSquirrel, watchView } from "./page.ts";
import { connectChoice, headline, mapViewBox, matchesSearch, pickerGroups } from "./text.ts";
import type { MapPoint, PickerEntry } from "./text.ts";

const home = find("#home", HTMLElement);
const canvas = find("#canvas", HTMLElement);
const pin = find("#pin", HTMLElement);
const title = find("#title", HTMLElement);
const place = find("#place", HTMLElement);
const address = find("#address", HTMLElement);
const details = find("#details", HTMLElement);
const switchCountry = find("#switch", HTMLButtonElement);
const importProxies = find("#import", HTMLButtonElement);
const connect = find("#connect", HTMLButtonElement);
const disconnect = find("#disconnect", HTMLButtonElement);
const problem = find("#problem", HTMLElement);
const countries = find("#countries", HTMLElement);
const search = find("#search", HTMLInputElement);
const list = find("#list", HTMLElement);

let view: View | null = null;
let shownWords = "";
let shownList = "";

function show(next: View): void {
  view = next;
  showSquirrel(next.situation);
  showHome(next);
  showList(next);
  void showMap(headline(next).country);
}

// The main view

function showHome(next: View): void {
  const now = headline(next);
  canvas.dataset["status"] = now.status;
  // Screen readers read this part again after every change, so leave it alone without one.
  const words = JSON.stringify([now.title, now.place, now.address, now.sentences]);
  if (words !== shownWords) {
    shownWords = words;
    title.textContent = now.title;
    place.textContent = now.place;
    address.textContent = now.address;
    details.replaceChildren(...now.sentences.map((sentence) => make("p", {}, sentence)));
  }
  address.classList.toggle("endpoint", now.isEndpoint);
  details.dataset["tone"] = now.tone;

  const focused = document.activeElement;
  // Another country does not help while something else controls the proxy.
  const hasChoice = connectChoice(next) !== null;
  switchCountry.hidden = !hasChoice || next.situation.kind === "unprotected";
  importProxies.hidden = hasChoice;
  showButton(connect, now.connect);
  showButton(disconnect, now.disconnect);
  // The button that was pressed often goes away. Its neighbour takes the focus over.
  if (focused === connect && connect.hidden) {
    disconnect.focus();
  } else if (focused === disconnect && disconnect.hidden) {
    connect.focus();
  }
}

function showButton(button: HTMLButtonElement, label: string | null): void {
  button.hidden = label === null;
  button.textContent = label;
}

async function run(command: Command): Promise<void> {
  problem.textContent = "";
  const reply = await send(command);
  if (reply.type === "failed") {
    problem.textContent = reply.message;
  }
}

// The map

const map = loadMap();

type MapPoints = Readonly<Record<CountryCode, MapPoint>>;

async function loadMap(): Promise<{ svg: Element; points: MapPoints }> {
  const files = await Promise.all([fetch("map/world-map.svg"), fetch("map/country-points.json")]);
  const drawing = await files[0].text();
  // A test holds this file to the list of countries.
  // oxlint-disable-next-line typescript/no-unsafe-type-assertion
  const points = (await files[1].json()) as MapPoints;
  const { documentElement } = new DOMParser().parseFromString(drawing, "image/svg+xml");
  const svg = document.importNode(documentElement, true);
  svg.setAttribute("class", "map");
  svg.setAttribute("aria-hidden", "true");
  return { svg, points };
}

/** Moves the map to `country` and lights it. `data-status` on the canvas sets the colour. */
async function showMap(country: CountryCode | null): Promise<void> {
  const { svg, points } = await map;
  svg.setAttribute("viewBox", mapViewBox(country && points[country]));
  svg.querySelector("[data-on]")?.removeAttribute("data-on");
  if (country) {
    // Small territories have a point and no shape.
    svg.querySelector(`#${country}`)?.setAttribute("data-on", "");
  }
  pin.hidden = !country;
  if (!svg.isConnected) {
    canvas.prepend(svg);
  }
}

// The list of countries

function showList(next: View): void {
  const groups = pickerGroups(next);
  const isConnected = next.situation.kind === "connected" || next.situation.kind === "desktop";
  const current = isConnected ? next.choice : null;
  // A new list would take the focus away, so make one only when something in it changed.
  const content = JSON.stringify([groups, search.value, current]);
  if (content === shownList) {
    return;
  }
  shownList = content;
  const sections = groups
    .map(({ title: name, entries }) => ({
      name,
      rows: entries
        .filter((entry) => matchesSearch(entry, search.value))
        .map((entry) => make("li", {}, entryRow(entry, isSameChoice(entry.choice, current)))),
    }))
    .filter(({ rows }) => rows.length > 0)
    .map(({ name, rows }) =>
      make("section", {}, make("h2", {}, name), make("ul", { className: "group" }, ...rows)),
    );
  list.replaceChildren(...(sections.length > 0 ? sections : [emptyList(groups.length > 0)]));
}

function entryRow({ choice, label, note }: PickerEntry, isCurrent: boolean): HTMLButtonElement {
  const row = make(
    "button",
    { type: "button", className: "row entry" },
    ...(isCurrent ? [icon("check")] : []),
    ...(choice.country ? [flag(choice.country)] : []),
    make("span", { className: "name" }, label),
    make("span", { className: "note", title: note }, note),
  );
  if (isCurrent) {
    row.setAttribute("aria-current", "true");
  }
  row.addEventListener("click", () => {
    showCountries(false);
    // Choosing the connection in use again must not interrupt it.
    if (!isCurrent) {
      void run({ type: "turn_on", choice });
    }
  });
  return row;
}

/** Some flags are nearly the same, so the name always stands beside it and `alt` stays empty. */
function flag(country: CountryCode): HTMLImageElement {
  // `loading` comes first, or the image starts to load before it is in the page.
  return make("img", { className: "flag", alt: "", loading: "lazy", src: `flags/${country}.svg` });
}

function emptyList(isSearch: boolean): HTMLElement {
  const query = search.value.trim();
  return make(
    "p",
    { className: "empty" },
    isSearch
      ? `No countries match "${query}". Clear the search to see all.`
      : "No countries yet. Import proxies in settings, or start the desktop app.",
  );
}

function showCountries(isOpen: boolean): void {
  home.hidden = isOpen;
  countries.hidden = !isOpen;
  if (isOpen) {
    search.focus();
    return;
  }
  search.value = "";
  if (view) {
    showList(view);
  }
  switchCountry.focus();
}

switchCountry.addEventListener("click", () => showCountries(true));
find("#back", HTMLButtonElement).addEventListener("click", () => showCountries(false));
countries.addEventListener("keydown", (event) => {
  // The browser closes the popup on Escape. Here it goes back, and first it clears the search.
  if (event.key === "Escape" && search.value === "") {
    event.preventDefault();
    showCountries(false);
  }
});
search.addEventListener("input", () => {
  if (view) {
    showList(view);
  }
});
connect.addEventListener("click", () => {
  const choice: Choice | null = view && connectChoice(view);
  if (choice) {
    void run({ type: "turn_on", choice });
  }
});
disconnect.addEventListener("click", () => void run({ type: "turn_off" }));
for (const button of document.querySelectorAll("[data-open-options]")) {
  button.addEventListener("click", () => void chrome.runtime.openOptionsPage());
}
watchView(show);
