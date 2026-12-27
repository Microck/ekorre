/**
 * Reads proxy lists with the grammar of `crates/ekorre-core/src/import.rs`. The structure follows
 * that file function by function, and `fixtures/import-cases.json` holds both to one behaviour.
 */

import { credentialsUnlessEmpty, formatEndpoint } from "./value.ts";
import type { Credentials, Scheme, UpstreamProxy } from "./value.ts";

export type ImportError =
  | "unknown_scheme"
  | "missing_port"
  | "bad_port"
  | "bad_host"
  | "bad_encoding"
  | "duplicate";

export type ParsedOutcome =
  | ({ readonly type: "parsed" } & UpstreamProxy)
  | { readonly type: "ambiguous"; readonly readings: ReadonlyArray<string> }
  | { readonly type: "invalid"; readonly reason: ImportError };

export interface ParsedRow {
  /** Counts every line of the text, from 1. */
  readonly line: number;
  readonly outcome: ParsedOutcome;
}

interface Endpoint {
  readonly host: string;
  readonly port: number;
}

/** Stops the reading of one line. It never leaves this module. */
class LineError extends Error {
  constructor(readonly reason: ImportError) {
    super(reason);
  }
}

/** Reads one proxy per line. Skips blank lines and lines that start with `#`. */
export function parseList(text: string, defaultScheme: Scheme): Array<ParsedRow> {
  const seen = new Set<string>();
  const rows: Array<ParsedRow> = [];
  // Windows editors put a byte order mark at the start of a file.
  const lines = text.replace(/^\uFEFF/, "").split(/\r\n|\r|\n/);
  for (const [index, untrimmed] of lines.entries()) {
    const line = trim(untrimmed);
    if (line === "" || line.startsWith("#")) {
      continue;
    }
    let outcome = parseLine(line, defaultScheme);
    if (outcome.type === "parsed") {
      const key = proxyKey(outcome);
      if (seen.has(key)) {
        outcome = { type: "invalid", reason: "duplicate" };
      }
      seen.add(key);
    }
    rows.push({ line: index + 1, outcome });
  }
  return rows;
}

/**
 * The same for two proxies that agree in full. Proxies that differ only in the login are separate
 * exits, because some providers put the country in the username or the password.
 */
export function proxyKey({ scheme, host, port, credentials }: UpstreamProxy): string {
  return JSON.stringify([scheme, host, port, credentials?.username, credentials?.password]);
}

/** `String.trim` also removes byte order marks and keeps U+0085, and Rust does the opposite. */
function trim(line: string): string {
  return line.replaceAll(/^\p{White_Space}+|\p{White_Space}+$/gu, "");
}

function parseLine(line: string, defaultScheme: Scheme): ParsedOutcome {
  try {
    return readLine(line, defaultScheme);
  } catch (error) {
    if (error instanceof LineError) {
      return { type: "invalid", reason: error.reason };
    }
    throw error;
  }
}

function readLine(line: string, defaultScheme: Scheme): ParsedOutcome {
  const uri = splitOnce(line, "://");
  // Tells `http://host:80` from `host:80:alice:http://x`, where `://` belongs to a password.
  if (uri && /^[a-z][a-z0-9+.-]*$/i.test(uri[0])) {
    return { type: "parsed", ...parseUri(uri[0], uri[1]) };
  }

  // The two forms with a login can both fit one line, because a password may hold `:` and `@`.
  // Read the line each way, and accept it only when exactly one way works.
  const loginLast = attempt(() => parseLoginLast(line, defaultScheme));
  const at = line.lastIndexOf("@");
  if (at === -1) {
    if (loginLast instanceof LineError) {
      throw loginLast;
    }
    const second = reversedReading(line, defaultScheme);
    return second && proxyKey(second) !== proxyKey(loginLast)
      ? ambiguous(loginLast, second)
      : { type: "parsed", ...loginLast };
  }
  const loginFirst = attempt(() =>
    parseLoginFirst(line.slice(0, at), line.slice(at + 1), defaultScheme),
  );
  if (loginLast instanceof LineError) {
    if (loginFirst instanceof LineError) {
      throw loginFirst;
    }
    return { type: "parsed", ...loginFirst };
  }
  return loginFirst instanceof LineError || proxyKey(loginFirst) === proxyKey(loginLast)
    ? { type: "parsed", ...loginLast }
    : ambiguous(loginLast, loginFirst);
}

function attempt<T>(read: () => T): T | LineError {
  try {
    return read();
  } catch (error) {
    if (error instanceof LineError) {
      return error;
    }
    throw error;
  }
}

function ambiguous(first: Endpoint, second: Endpoint): ParsedOutcome {
  const readings = [first, second].map(({ host, port }) => formatEndpoint(host, port));
  return { type: "ambiguous", readings };
}

const SCHEME_NAMES = new Map<string, Scheme>([
  ["http", "http"],
  ["https", "https"],
  ["socks4", "socks4"],
  ["socks4a", "socks4"],
  ["socks5", "socks5"],
  ["socks5h", "socks5"],
]);

/** `scheme://host:port` or `scheme://user:pass@host:port`, with the login percent-encoded. */
function parseUri(schemeName: string, rest: string): UpstreamProxy {
  const scheme = SCHEME_NAMES.get(schemeName.toLowerCase());
  if (!scheme) {
    throw new LineError("unknown_scheme");
  }
  const tailAt = rest.search(/[/?#]/);
  const authority = tailAt === -1 ? rest : rest.slice(0, tailAt);
  const tail = tailAt === -1 ? "" : rest.slice(tailAt);
  // Browsers and shells add a final slash when they copy a URL; any other path/query/fragment is rejected.
  if (tail !== "" && tail !== "/") {
    throw new LineError("bad_port");
  }
  const at = authority.lastIndexOf("@");
  const { host, port } = splitEndpoint(authority.slice(at + 1));
  const [username, password] = splitLogin(at === -1 ? "" : authority.slice(0, at));
  const credentials = makeCredentials(percentDecode(username), percentDecode(password));
  return { scheme, host, port, credentials };
}

/** `user:pass@host:port`, already split at the last `@`. */
function parseLoginFirst(login: string, endpoint: string, scheme: Scheme): UpstreamProxy {
  const { host, port } = splitEndpoint(endpoint);
  return { scheme, host, port, credentials: makeCredentials(...splitLogin(login)) };
}

/** `host:port` or `host:port:user:pass`. The password may contain `:`. */
function parseLoginLast(line: string, scheme: Scheme): UpstreamProxy {
  const [host, rest] = splitHost(line);
  if (rest === null) {
    throw new LineError("missing_port");
  }
  const [port, login] = splitOnce(rest, ":") ?? [rest, null];
  let credentials: Credentials | null = null;
  if (login !== null) {
    const fields = splitOnce(login, ":");
    if (!fields) {
      throw new LineError("bad_port");
    }
    credentials = makeCredentials(...fields);
  }
  return { scheme, host, port: parsePort(port), credentials };
}

/** A line that also reads as `user:pass:host:port`. */
function reversedReading(line: string, scheme: Scheme): UpstreamProxy | null {
  const first = splitOnce(line, ":");
  if (!first) {
    return null;
  }
  const second = splitOnce(first[1], ":");
  if (!second) {
    return null;
  }
  const proxy = attempt(() => parseLoginFirst(`${first[0]}:${second[0]}`, second[1], scheme));
  return proxy instanceof LineError ? null : proxy;
}

/** Splits at the first `:`. A login without one is a username. */
function splitLogin(login: string): [string, string] {
  return splitOnce(login, ":") ?? [login, ""];
}

/**
 * `null` when there is no login at all. HTTP does not allow control characters in a login (RFC
 * 7617), and a zero byte would end a SOCKS4 username early.
 */
function makeCredentials(username: string, password: string): Credentials | null {
  // oxlint-disable-next-line no-control-regex -- finding control characters is the purpose
  if (/[\u0000-\u001F\u007F]/.test(username + password)) {
    throw new LineError("bad_encoding");
  }
  return credentialsUnlessEmpty(username, password);
}

function percentDecode(text: string): string {
  if (/%(?![0-9a-f]{2})/i.test(text)) {
    throw new LineError("bad_encoding");
  }
  try {
    return decodeURIComponent(text);
  } catch {
    // The bytes are not UTF-8.
    throw new LineError("bad_encoding");
  }
}

/** `host:port`, with brackets around an IPv6 address. */
export function readEndpoint(text: string): Endpoint | null {
  const endpoint = attempt(() => splitEndpoint(text));
  return endpoint instanceof LineError ? null : endpoint;
}

function splitEndpoint(text: string): Endpoint {
  const [host, port] = splitHost(text);
  if (port === null) {
    throw new LineError("missing_port");
  }
  return { host, port: parsePort(port) };
}

/** The host in lower case without brackets, and what follows the next `:`. */
function splitHost(text: string): [string, string | null] {
  if (text.startsWith("[")) {
    const [address, rest] = splitOnce(text.slice(1), "]") ?? ["", ""];
    const canonical = canonicalIpv6(address);
    if (canonical === null || (rest !== "" && !rest.startsWith(":"))) {
      throw new LineError("bad_host");
    }
    return [canonical, rest === "" ? null : rest.slice(1)];
  }
  const [host, rest] = splitOnce(text, ":") ?? [text, null];
  // `fe80::7` would otherwise read as the host `fe80` with a bad port.
  if (!isNameOrIpv4(host) || isIpv6(text)) {
    throw new LineError("bad_host");
  }
  return [host.toLowerCase(), rest];
}

/** Lower-cases hostnames and canonicalizes IPv6 addresses per RFC 5952. */
export function canonicalHost(host: string): string {
  const unbracketed = host.replace(/^\[(.*)\]$/, "$1");
  return canonicalIpv6(unbracketed) ?? unbracketed.toLowerCase();
}

function parseIpv6Groups(text: string): Array<number> | null {
  const sides = text.split("::");
  if (sides.length > 2) {
    return null;
  }
  const parsed: Array<Array<number>> = [];
  for (const [index, side] of sides.entries()) {
    const groups: Array<number> = [];
    const parts = side === "" ? [] : side.split(":");
    for (const [position, part] of parts.entries()) {
      const isLast = index === sides.length - 1 && position === parts.length - 1;
      if (/^[0-9a-f]{1,4}$/i.test(part)) {
        groups.push(Number.parseInt(part, 16));
      } else if (isLast && isIpv4(part)) {
        const octets = part.split(".").map(Number);
        groups.push(((octets[0] ?? 0) << 8) | (octets[1] ?? 0), ((octets[2] ?? 0) << 8) | (octets[3] ?? 0));
      } else {
        return null;
      }
    }
    parsed.push(groups);
  }
  const [left, right] = parsed;
  if (!left) {
    return null;
  }
  if (!right) {
    return left.length === 8 ? left : null;
  }
  const missing = 8 - left.length - right.length;
  return missing >= 1 ? [...left, ...Array<number>(missing).fill(0), ...right] : null;
}

function canonicalIpv6(text: string): string | null {
  const groups = parseIpv6Groups(text);
  if (!groups) {
    return null;
  }
  // Find the longest run of at least two consecutive zero groups (RFC 5952 §4.2).
  let bestStart = -1;
  let bestLen = 1;
  let runStart = -1;
  for (let i = 0; i <= groups.length; i += 1) {
    if (i < groups.length && groups[i] === 0) {
      if (runStart === -1) {
        runStart = i;
      }
    } else if (runStart !== -1) {
      const len = i - runStart;
      if (len > bestLen) {
        bestStart = runStart;
        bestLen = len;
      }
      runStart = -1;
    }
  }
  const hex = groups.map((g) => g.toString(16));
  if (bestStart === -1) {
    return hex.join(":");
  }
  const before = hex.slice(0, bestStart).join(":");
  const after = hex.slice(bestStart + bestLen).join(":");
  return `${before}::${after}`;
}

/** Whether `host` is one that this module would return. */
export function isHost(host: string): boolean {
  return host === host.toLowerCase() && (isNameOrIpv4(host) || isIpv6(host));
}

function isNameOrIpv4(host: string): boolean {
  const labels = host.split(".");
  // System resolvers read `1.2.3` as an address in an old notation, so a host that ends in a
  // number must be a whole IPv4 address.
  if (/^\d+$/.test(labels.at(-1) ?? "")) {
    return isIpv4(host);
  }
  return (
    host.length <= 253 &&
    labels.every((label) => /^(?!-)[a-z0-9_-]{1,63}$/i.test(label) && !label.endsWith("-"))
  );
}

export function isIpv4(text: string): boolean {
  const parts = text.split(".");
  return parts.length === 4 && parts.every((part) => /^(0|[1-9]\d{0,2})$/.test(part) && Number(part) <= 255);
}

function isIpv6(text: string): boolean {
  const sides = text.split("::");
  if (sides.length > 2) {
    return false;
  }
  let groups = 0;
  for (const [index, side] of sides.entries()) {
    const parts = side === "" ? [] : side.split(":");
    for (const [position, part] of parts.entries()) {
      // An IPv4 address may fill the last two groups of the whole address.
      const isLast = index === sides.length - 1 && position === parts.length - 1;
      if (/^[0-9a-f]{1,4}$/i.test(part)) {
        groups += 1;
      } else if (isLast && isIpv4(part)) {
        groups += 2;
      } else {
        return false;
      }
    }
  }
  // `::` stands for at least one group.
  return sides.length === 2 ? groups <= 7 : groups === 8;
}

function parsePort(text: string): number {
  const port = /^\d+$/.test(text) ? Number(text) : 0;
  if (port < 1 || port > 65_535) {
    throw new LineError("bad_port");
  }
  return port;
}

function splitOnce(text: string, separator: string): [string, string] | null {
  const at = text.indexOf(separator);
  return at === -1 ? null : [text.slice(0, at), text.slice(at + separator.length)];
}
