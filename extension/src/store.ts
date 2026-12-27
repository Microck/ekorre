/** What the extension keeps, and the backup file. Everything stays in this browser profile. */

import { isPort, isRecord } from "./native/protocol.ts";
import type { Choice, Prepared } from "./route.ts";
import { isCountryCode } from "./shared/countries.ts";
import type { CountryCode } from "./shared/countries.ts";
import { canonicalHost, isHost, parseList, proxyKey } from "./shared/import.ts";
import type { ParsedRow } from "./shared/import.ts";
import { TemplateError, readProviderLine, resolveAccount, validateAccount } from "./shared/template.ts";
import type { EndpointTemplate, ProviderAccount, ProviderTemplate } from "./shared/template.ts";
import { SCHEMES } from "./shared/value.ts";
import type { Credentials, Scheme, UpstreamProxy } from "./shared/value.ts";

export interface OwnProxy extends UpstreamProxy {
  readonly id: string;
  /**
   * Set by the user. Without a probe there is no other way to know it. Where Ekorre can ask the
   * provider for a country, it is only the one to offer first.
   */
  readonly country: CountryCode | null;
}

export interface OwnAccount extends ProviderAccount {
  readonly id: string;
}

/** The part that a backup holds. */
export interface Inventory {
  readonly proxies: ReadonlyArray<OwnProxy>;
  readonly accounts: ReadonlyArray<OwnAccount>;
  readonly blockWebRtc: boolean;
}

export interface Saved extends Inventory {
  /** Stays after a disconnect, so that the popup can offer it again. */
  readonly choice: Choice | null;
  readonly isOn: boolean;
  /** The value of `{session}` for each account and country in use. */
  readonly sessions: Readonly<Record<string, string>>;
}

export const EMPTY: Saved = {
  proxies: [],
  accounts: [],
  blockWebRtc: true,
  choice: null,
  isOn: false,
  sessions: {},
};

export interface ImportResult {
  readonly saved: Saved;
  readonly added: number;
}

/** Adds every row that reads as one proxy and is not saved yet. */
export function addProxies(
  saved: Saved,
  list: { text: string; scheme: Scheme; country: CountryCode | null },
): ImportResult {
  const known = new Set(saved.proxies.map(proxyKey));
  const added = parseList(list.text, list.scheme).flatMap(({ outcome }: ParsedRow) => {
    if (outcome.type !== "parsed") {
      return [];
    }
    const key = proxyKey(outcome);
    if (known.has(key)) {
      return [];
    }
    known.add(key);
    const { scheme, host, port, credentials } = outcome;
    const id = crypto.randomUUID();
    return [{ id, scheme, host, port, credentials, country: list.country }];
  });
  return { saved: { ...saved, proxies: [...saved.proxies, ...added] }, added: added.length };
}

/** Throws a `TemplateError` when the account cannot work. */
export function addAccount(saved: Saved, account: ProviderAccount): Saved {
  validateAccount(account);
  return { ...saved, accounts: [...saved.accounts, { ...account, id: crypto.randomUUID() }] };
}

/** Removing the proxy in use blocks traffic. It must not send it out directly. */
export function removeSource(saved: Saved, id: string): Saved {
  const prefix = `${id}/`;
  const sessions = Object.fromEntries(
    Object.entries(saved.sessions).filter(([key]) => !key.startsWith(prefix)),
  );
  return {
    ...saved,
    proxies: saved.proxies.filter((proxy) => proxy.id !== id),
    accounts: saved.accounts.filter((account) => account.id !== id),
    sessions,
  };
}

export function sessionKey(account: string, country: CountryCode): string {
  return `${account}/${country}`;
}

/** The user's own proxy behind `choice`. */
export function resolveChoice(
  saved: Saved,
  choice: Extract<Choice, { via: "own" }>,
): UpstreamProxy | Extract<Prepared, { problem: string }> {
  const proxy = saved.proxies.find(({ id }) => id === choice.source);
  if (proxy) {
    const line = choice.country && readProviderLine(proxy);
    return line && choice.country ? line.ask(choice.country) : proxy;
  }
  const account = saved.accounts.find(({ id }) => id === choice.source);
  const { country } = choice;
  if (!account || !country || !account.countries.includes(country)) {
    return { problem: "This proxy was removed. Choose another one." };
  }
  const session = saved.sessions[sessionKey(account.id, country)];
  if (session === undefined) {
    return { problem: "This connection has ended. Connect again." };
  }
  try {
    return resolveAccount(account, country, session);
  } catch (error) {
    if (error instanceof TemplateError) {
      return { problem: error.message };
    }
    throw error;
  }
}

const BACKUP_FORMAT = "ekorre-extension";
const BACKUP_VERSION = 1;

export function writeBackup({ proxies, accounts, blockWebRtc }: Inventory): string {
  const backup = { format: BACKUP_FORMAT, version: BACKUP_VERSION, blockWebRtc, proxies, accounts };
  return `${JSON.stringify(backup, null, 2)}\n`;
}

/** The message is for the user, and never quotes the file, because it holds passwords. */
export class BackupError extends Error {}

export function readBackup(text: string): Inventory {
  let backup: unknown;
  try {
    backup = JSON.parse(text);
  } catch {
    throw new BackupError("This file is not JSON. Nothing was changed.");
  }
  if (!isRecord(backup) || backup["format"] !== BACKUP_FORMAT) {
    throw new BackupError("This file is not a backup of the Ekorre extension. Nothing was changed.");
  }
  if (backup["version"] !== BACKUP_VERSION) {
    throw new BackupError(
      `This backup has version ${String(backup["version"])}, and this extension reads only version ${BACKUP_VERSION}. Nothing was changed.`,
    );
  }
  const { blockWebRtc, proxies, accounts } = backup;
  const ids = new Set<string>();
  const read = <T extends { id: string }>(list: unknown, one: (value: unknown) => T | null): Array<T> => {
    if (!Array.isArray(list)) {
      throw damaged("a list is missing");
    }
    return list.map((value, index) => {
      const item = one(value);
      if (!item || ids.has(item.id)) {
        throw damaged(`entry ${index + 1} cannot be used`);
      }
      ids.add(item.id);
      return item;
    });
  };
  if (typeof blockWebRtc !== "boolean") {
    throw damaged("a setting is missing");
  }
  return { blockWebRtc, proxies: read(proxies, readProxy), accounts: read(accounts, readAccount) };
}

function damaged(detail: string): BackupError {
  return new BackupError(`This backup is damaged: ${detail}. Nothing was changed.`);
}

function readProxy(value: unknown): OwnProxy | null {
  if (!isRecord(value)) {
    return null;
  }
  const { id, scheme, host, port, country } = value;
  const credentials = readCredentials(value["credentials"]);
  return isId(id) &&
    isScheme(scheme) &&
    typeof host === "string" &&
    isHost(host) &&
    isPort(port) &&
    credentials !== undefined &&
    (country === null || isCountryCode(country))
    ? { id, scheme, host: canonicalHost(host), port, credentials, country }
    : null;
}

function readCredentials(value: unknown): Credentials | null | undefined {
  if (value === null) {
    return null;
  }
  if (!isRecord(value)) {
    return undefined;
  }
  const { username, password } = value;
  if (typeof username !== "string" || typeof password !== "string") {
    return undefined;
  }
  // Empty credentials must be represented as `null`, and control characters are forbidden.
  // oxlint-disable-next-line no-control-regex -- finding control characters is the purpose
  if ((username === "" && password === "") || /[\u0000-\u001F\u007F]/.test(username + password)) {
    return undefined;
  }
  return { username, password };
}

function readAccount(value: unknown): OwnAccount | null {
  if (!isRecord(value)) {
    return null;
  }
  const { id, scheme, username, password, port, countries, session } = value;
  const template = readTemplate(value["template"]);
  if (
    !isId(id) ||
    !template ||
    !isScheme(scheme) ||
    typeof username !== "string" ||
    typeof password !== "string" ||
    !(port === null || isPort(port)) ||
    !(Array.isArray(countries) && countries.every(isCountryCode)) ||
    !(session === "sticky" || session === "rotating")
  ) {
    return null;
  }
  const account: OwnAccount = { id, template, scheme, username, password, port, countries, session };
  try {
    validateAccount(account);
    return account;
  } catch {
    return null;
  }
}

/** Also reads the template that a user writes by hand. `null` when its shape is wrong. */
export function readTemplate(value: unknown): ProviderTemplate | null {
  if (!isRecord(value)) {
    return null;
  }
  const { id, name, schemes, documented_ports, docs_url } = value;
  const rotating = readForm(value["rotating"]);
  const sticky = value["sticky"] === null ? null : readForm(value["sticky"]);
  return typeof id === "string" &&
    typeof name === "string" &&
    Array.isArray(schemes) &&
    schemes.every(isScheme) &&
    rotating &&
    sticky !== undefined &&
    Array.isArray(documented_ports) &&
    documented_ports.every(isPort) &&
    (docs_url === null || typeof docs_url === "string")
    ? { id, name, schemes, rotating, sticky, documented_ports, docs_url }
    : null;
}

function readForm(value: unknown): EndpointTemplate | undefined {
  if (!isRecord(value)) {
    return undefined;
  }
  const { endpoint, scheme_endpoints, username, password } = value;
  if (
    typeof endpoint !== "string" ||
    typeof username !== "string" ||
    typeof password !== "string" ||
    !(scheme_endpoints === undefined || isSchemeEndpoints(scheme_endpoints))
  ) {
    return undefined;
  }
  // Most providers have one endpoint for all schemes, and then a backup has no such field.
  return { endpoint, ...(scheme_endpoints && { scheme_endpoints }), username, password };
}

function isSchemeEndpoints(value: unknown): value is Partial<Record<Scheme, string>> {
  return (
    isRecord(value) &&
    Object.entries(value).every(([scheme, endpoint]) => isScheme(scheme) && typeof endpoint === "string")
  );
}

function isId(value: unknown): value is string {
  return typeof value === "string" && value !== "";
}

function isScheme(value: unknown): value is Scheme {
  return SCHEMES.some((scheme) => scheme === value);
}
