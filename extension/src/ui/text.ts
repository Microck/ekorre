/** Turns state into words and list entries. Pure, so that tests can read it without a page. */

import type { SourceView, View } from "../messages.ts";
import { isSameChoice } from "../route.ts";
import type { Choice } from "../route.ts";
import { COUNTRIES, compareCountries, countryName, isCountryCode } from "../shared/countries.ts";
import type { CountryCode } from "../shared/countries.ts";
import type { ImportError, ParsedRow } from "../shared/import.ts";
import type { ProviderTemplate } from "../shared/template.ts";
import { formatEndpoint } from "../shared/value.ts";

/** The keys of `status` in `assets/theme.json`. */
export type StatusName = "connected" | "connecting" | "disconnected" | "blocked";

/** Everything on the main view of the popup. An empty text or a `null` label is not shown. */
export interface Headline {
  readonly status: StatusName;
  readonly title: string;
  /** Lit on the map, with the squirrel on it. */
  readonly country: CountryCode | null;
  readonly place: string;
  /** What carries the traffic, below the place. */
  readonly address: string;
  /** The address is a `host:port`, and not words. */
  readonly isEndpoint: boolean;
  readonly sentences: ReadonlyArray<string>;
  /** The colour of the sentences: `text-primary`, `text-secondary` or `warning-text`. */
  readonly tone: "strong" | "quiet" | "warning";
  readonly connect: "Connect" | "Try again" | null;
  readonly disconnect: "Disconnect" | "Cancel" | null;
}

export function headline(view: View): Headline {
  const { situation } = view;
  const choice = connectChoice(view);
  const base = {
    country: choice?.country ?? null,
    place: placeName(view, choice),
    address: "",
    isEndpoint: false,
    tone: "strong",
    connect: null,
    disconnect: "Disconnect",
  } as const;
  switch (situation.kind) {
    case "off":
      return {
        ...base,
        status: "disconnected",
        title: "Disconnected",
        sentences: choice ? [] : ["Import proxies, or start the desktop app."],
        tone: choice ? "quiet" : "strong",
        connect: choice && "Connect",
        disconnect: null,
      };
    case "connecting":
      return {
        ...base,
        status: "connecting",
        title: "Connecting",
        sentences: [
          view.coversPrivateWindows
            ? "Browser traffic stays blocked until the connection is ready."
            : "Traffic in regular windows stays blocked until the connection is ready.",
          ...privateWindowGap(view),
        ],
        disconnect: "Cancel",
      };
    case "connected": {
      const missing = gaps(view);
      return {
        ...base,
        ...addressOf(view),
        status: view.isLoginRejected ? "blocked" : "connected",
        title: view.isLoginRejected ? "Login failed" : "Connected",
        sentences: view.isLoginRejected ? missing : ["Only this browser uses the proxy.", ...missing],
        tone: missing.length > 0 ? "warning" : "quiet",
      };
    }
    // The desktop tunnel has no such gaps, because it carries every window.
    case "desktop": {
      const now = { ...base, ...addressOf(view), status: "connected", title: "Connected" } as const;
      const { seen } = situation;
      if (!seen) {
        return { ...now, sentences: [], tone: "quiet" };
      }
      return {
        ...now,
        country: seen,
        place: countryName(seen),
        sentences: [`You picked ${base.place}, but websites see ${countryName(seen)}.`],
        tone: "warning",
      };
    }
    case "blocked": {
      const lead = view.coversPrivateWindows
        ? `No web traffic leaves this browser. ${situation.reason}`
        : `Regular browser traffic is blocked. ${situation.reason}`;
      return {
        ...base,
        status: "blocked",
        title: "Blocked connection",
        sentences: [lead, ...privateWindowGap(view)],
        connect: "Try again",
      };
    }
    case "unprotected":
      return {
        ...base,
        status: "disconnected",
        title: "Not protected",
        sentences: [situation.reason],
        connect: "Try again",
      };
  }
}

/** What the Connect button uses: the last choice while it still exists, or else the first entry. */
export function connectChoice(view: View): Choice | null {
  const { choice, situation, sources, desktopCountries } = view;
  const entries = pickerGroups(view).flatMap((group) => group.entries);
  // Not one that the user never named, although Ekorre could ask for it. The desktop app starts its
  // list with the countries that the user named there.
  const isNamed = ({ choice: { country, ...via } }: PickerEntry): boolean =>
    via.via === "desktop"
      ? country === desktopCountries?.[0]
      : country === null || sources.some(({ id, countries }) => id === via.source && countries.includes(country));
  // The countries of the desktop app arrive a moment after the popup opens, so `null` says
  // nothing about the choice; once the list has arrived, drop a removed desktop country.
  const isUsable =
    situation.kind !== "off" ||
    (choice?.via === "desktop" &&
      (desktopCountries === null || desktopCountries.includes(choice.country))) ||
    entries.some((entry) => isSameChoice(entry.choice, choice));
  return isUsable ? choice : ((entries.find(isNamed) ?? entries[0])?.choice ?? null);
}

function addressOf(view: View): Pick<Headline, "address" | "isEndpoint"> {
  const { situation, choice } = view;
  if (choice?.via !== "own") {
    const address =
      situation.kind === "desktop" ? "Using desktop connection" : "Through the desktop app";
    return { address, isEndpoint: false };
  }
  // Without a country, the place already names the proxy.
  const source = choice.country ? findSource(view, choice.source) : undefined;
  return {
    address: source?.label ?? "Country not set",
    isEndpoint: source?.isAccount === false,
  };
}

function privateWindowGap(view: View): Array<string> {
  return view.coversPrivateWindows
    ? []
    : ["Private windows connect directly. Allow Ekorre in private windows in your browser's extension settings."];
}

/** What the connection does not do, although the word "Connected" suggests it. */
function gaps(view: View): Array<string> {
  return [
    ...(view.isLoginRejected
      ? ["The proxy rejected your username or password. Check your login in settings."]
      : []),
    ...(view.webRtcProblem === null ? [] : [view.webRtcProblem]),
    ...privateWindowGap(view),
  ];
}

function findSource(view: View, id: string): SourceView | undefined {
  return view.sources.find((source) => source.id === id);
}

function placeName(view: View, choice: Choice | null): string {
  if (choice?.country) {
    return countryName(choice.country);
  }
  return choice?.via === "own" ? (findSource(view, choice.source)?.label ?? "") : "";
}

/** `[x, y, span]` in map units: the place of the pin, and the width that fills the popup. */
export type MapPoint = readonly [x: number, y: number, span: number];

/** The popup is 340 px wide, and the map is a square of 800 px with the pin at its centre. */
const MAP_SCALE = 800 / 340;

/** The part of `world-map.svg` to show, as a `viewBox`. */
export function mapViewBox(point: MapPoint | null): string {
  if (!point) {
    return "80 -580 2800 2800";
  }
  const [x, y, span] = point;
  const side = span * MAP_SCALE;
  return [x - side / 2, y - side / 2, side, side].join(" ");
}

export interface PickerEntry {
  readonly choice: Choice;
  readonly label: string;
  readonly note: string;
}

export interface PickerGroup {
  readonly title: string;
  readonly entries: ReadonlyArray<PickerEntry>;
}

function ownEntry({ id, label }: SourceView, country: CountryCode): PickerEntry {
  return { choice: { via: "own", source: id, country }, label: countryName(country), note: label };
}

/** Everything that the user can connect to, sorted by country. */
export function pickerGroups({ desktopCountries, sources }: View): Array<PickerGroup> {
  const desktop = (desktopCountries ?? [])
    .toSorted(compareCountries)
    .map((country): PickerEntry => ({
      choice: { via: "desktop", country },
      label: countryName(country),
      note: "",
    }));
  const own = sources.flatMap((source): Array<PickerEntry> => {
    const { id, label, countries, asksForCountry } = source;
    return countries.length === 0 && !asksForCountry
      ? [{ choice: { via: "own", source: id, country: null }, label, note: "Country not set" }]
      : countries.map((country) => ownEntry(source, country));
  });
  // Each other country gets one line, and not the same one for all of them: a provider can keep the
  // address of a port when the country in the login changes.
  const asking = sources.filter(({ asksForCountry }) => asksForCountry);
  const named = new Set(asking.flatMap(({ countries }) => countries));
  COUNTRIES.filter((country) => !named.has(country)).forEach((country, index) => {
    const source = asking[index % asking.length];
    if (source) {
      own.push(ownEntry(source, country));
    }
  });
  return [
    { title: "Desktop app", entries: desktop },
    { title: "This browser", entries: own.toSorted((a, b) => a.label.localeCompare(b.label, "en")) },
  ].filter(({ entries }) => entries.length > 0);
}

export function matchesSearch({ choice, label, note }: PickerEntry, search: string): boolean {
  // Without a country the note only says so, and "se" must not find "Country not set".
  const text = choice.country ? `${label} ${note} ${choice.country}` : label;
  return text.toLowerCase().includes(search.toLowerCase().trim());
}

const IMPORT_ERRORS: Record<ImportError, string> = {
  unknown_scheme: "Use http, https, socks4 or socks5.",
  missing_port: "Port is missing.",
  bad_port: "Port must be a number from 1 to 65535.",
  bad_host: "Host is not a valid name or address. Wrap IPv6 addresses in brackets.",
  bad_encoding: "Login has a bad % escape or control character.",
  duplicate: "This proxy is already in the list.",
};

/** One row of the import preview. It shows that there is a password, and never the password. */
export function describeRow({ line, outcome }: ParsedRow): { proxy: string; note: string } {
  switch (outcome.type) {
    case "parsed": {
      const { scheme, host, port, credentials } = outcome;
      const password = credentials?.password === "" ? "no password" : "with password";
      return {
        proxy: `${scheme}://${formatEndpoint(host, port)}`,
        note: credentials ? `Login ${credentials.username}, ${password}` : "No login",
      };
    }
    case "ambiguous":
      return {
        proxy: `Line ${line} skipped`,
        note: `This could be ${outcome.readings.join(" or ")}. Write it as scheme://user:password@host:port.`,
      };
    case "invalid":
      return { proxy: `Line ${line} skipped`, note: IMPORT_ERRORS[outcome.reason] };
  }
}

/** Reads "se, DE". Returns the first part that is not a country as `unknown`. */
export function readCountries(text: string): { countries: Array<CountryCode> } | { unknown: string } {
  const parts = text.split(/[\s,;]+/).filter((part) => part !== "");
  const countries: Array<CountryCode> = [];
  for (const part of parts) {
    // ASCII-only uppercasing so non-ASCII inputs such as "ß" never expand to "SS".
    const code = /^[a-zA-Z]{2}$/.test(part) ? part.toUpperCase() : "";
    if (!isCountryCode(code)) {
      return { unknown: part };
    }
    if (!countries.includes(code)) {
      countries.push(code);
    }
  }
  return { countries };
}

/** Shown before an account is saved, because websites on other ports will not load. */
export function portNotice({ name, documented_ports: ports }: ProviderTemplate): string {
  if (ports.length === 0) {
    return "";
  }
  const list = new Intl.ListFormat("en").format(ports.map(String));
  return `${name} opens only ${ports.length === 1 ? "port" : "ports"} ${list} by default. Sites on other ports may not load.`;
}

export const SORTED_COUNTRIES = COUNTRIES.toSorted(compareCountries);
