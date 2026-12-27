/**
 * The messages of `crates/ekorre-core/src/nmh.rs`. The extension asks for countries and leases, and
 * no request here can carry a proxy or a password of the user.
 */

import { isCountryCode } from "../shared/countries.ts";
import type { CountryCode } from "../shared/countries.ts";
import { isIpv4 } from "../shared/import.ts";

export const HOST_NAME = "dev.micr.ekorre";
export const PROTOCOL_VERSION = 1;

export type ExtensionRequest =
  | { readonly type: "hello"; readonly protocol: number }
  | { readonly type: "list_countries" }
  | { readonly type: "open_lease"; readonly country: CountryCode }
  | { readonly type: "close_lease"; readonly lease: string };

export interface ExtensionMessage {
  readonly id: number;
  readonly request: ExtensionRequest;
}

const PROTECTIONS = ["full_device", "proxy_aware_apps_only", "blocking", "none"] as const;

/** `country` is the one that the user picked, and set only when the device is connected. */
export interface DesktopStatus {
  readonly protection: (typeof PROTECTIONS)[number];
  readonly country: CountryCode | null;
  /** The country that websites see, when the exit check found another one. */
  readonly seen?: CountryCode;
}

/** One loopback port with a login that is made for it and works nowhere else. */
export interface Lease {
  readonly id: string;
  readonly country: CountryCode;
  readonly host: string;
  readonly port: number;
  readonly username: string;
  readonly password: string;
}

export type HostResponse =
  | { readonly type: "welcome"; readonly protocol: number; readonly desktop: DesktopStatus }
  | { readonly type: "countries"; readonly countries: ReadonlyArray<CountryCode> }
  | { readonly type: "lease"; readonly lease: Lease }
  | { readonly type: "done" };

export interface HostError {
  readonly code: string;
  readonly message: string;
}

export type HostOutcome = { readonly ok: HostResponse } | { readonly error: HostError };

export type HostMessage =
  | { readonly kind: "response"; readonly id: number; readonly outcome: HostOutcome }
  | { readonly kind: "event"; readonly event: HostEvent };

export type HostEvent =
  | { readonly type: "desktop_changed"; readonly desktop: DesktopStatus }
  /** The desktop app closed the port of a lease, perhaps one of another browser. */
  | { readonly type: "lease_ended"; readonly lease: string }
  | { readonly type: "daemon_lost" };

/** `null` for anything that `nmh.rs` cannot send. A route must never rest on a guess. */
export function readHostMessage(value: unknown): HostMessage | null {
  if (!isRecord(value)) {
    return null;
  }
  if (value["kind"] === "event") {
    const event = readEvent(value["event"]);
    return event && { kind: "event", event };
  }
  const { kind, id, outcome } = value;
  if (kind !== "response" || !isNonNegInt(id) || !isRecord(outcome)) {
    return null;
  }
  if (isRecord(outcome["error"])) {
    const { code, message } = outcome["error"];
    return typeof code === "string" && typeof message === "string"
      ? { kind, id, outcome: { error: { code, message } } }
      : null;
  }
  const ok = readResponse(outcome["ok"]);
  return ok && { kind, id, outcome: { ok } };
}

function readEvent(value: unknown): HostEvent | null {
  if (!isRecord(value)) {
    return null;
  }
  switch (value["type"]) {
    case "daemon_lost":
      return { type: "daemon_lost" };
    case "lease_ended": {
      const { lease } = value;
      return typeof lease === "string" ? { type: "lease_ended", lease } : null;
    }
    case "desktop_changed": {
      const desktop = readDesktop(value["desktop"]);
      return desktop && { type: "desktop_changed", desktop };
    }
    default:
      return null;
  }
}

function readResponse(value: unknown): HostResponse | null {
  if (!isRecord(value)) {
    return null;
  }
  switch (value["type"]) {
    case "welcome": {
      const desktop = readDesktop(value["desktop"]);
      const { protocol } = value;
      return desktop && isU32(protocol) ? { type: "welcome", protocol, desktop } : null;
    }
    case "countries": {
      const { countries } = value;
      return Array.isArray(countries) && countries.every(isCountryCode)
        ? { type: "countries", countries }
        : null;
    }
    case "lease": {
      const lease = readLease(value["lease"]);
      return lease && { type: "lease", lease };
    }
    case "done":
      return { type: "done" };
    default:
      return null;
  }
}

function readDesktop(value: unknown): DesktopStatus | null {
  if (!isRecord(value)) {
    return null;
  }
  const { country, seen } = value;
  const protection = PROTECTIONS.find((known) => known === value["protection"]);
  if (!protection || (country !== null && !isCountryCode(country))) {
    return null;
  }
  if (seen === undefined) {
    return { protection, country };
  }
  return isCountryCode(seen) ? { protection, country, seen } : null;
}

function readLease(value: unknown): Lease | null {
  if (!isRecord(value)) {
    return null;
  }
  const { id, country, host, port, username, password } = value;
  // The login crosses to this address in the clear, so it must not leave the computer.
  const isLoopback =
    typeof host === "string" && (host === "::1" || (isIpv4(host) && host.startsWith("127.")));
  return typeof id === "string" &&
    isCountryCode(country) &&
    isLoopback &&
    isPort(port) &&
    typeof username === "string" &&
    typeof password === "string"
    ? { id, country, host, port, username, password }
    : null;
}

function isNonNegInt(value: unknown): value is number {
  return typeof value === "number" && Number.isSafeInteger(value) && value >= 0;
}

function isU32(value: unknown): value is number {
  return isNonNegInt(value) && value <= 0xff_ff_ff_ff;
}

export function isPort(value: unknown): value is number {
  return typeof value === "number" && Number.isInteger(value) && value >= 1 && value <= 65_535;
}

/** The first step of reading an unknown value. The callers check each field. */
// oxlint-disable-next-line quality/no-unsafe-dictionary-type
export function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}
