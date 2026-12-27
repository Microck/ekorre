/**
 * Provider formats are data. This follows `crates/ekorre-core/src/template.rs`, and
 * `fixtures/template-cases.json` holds both to one behaviour.
 */

import lineFormats from "../../../crates/ekorre-core/data/provider-lines.json" with { type: "json" };
import presets from "../../../crates/ekorre-core/data/provider-presets.json" with { type: "json" };
import { isCountryCode } from "./countries.ts";
import type { CountryCode } from "./countries.ts";
import { canonicalHost, readEndpoint } from "./import.ts";
import { SCHEMES, credentialsUnlessEmpty } from "./value.ts";
import type { Scheme, UpstreamProxy } from "./value.ts";

export interface EndpointTemplate {
  /** `host:port` after expansion. */
  readonly endpoint: string;
  /** Replaces `endpoint` where the provider gives a scheme its own host or port. */
  readonly scheme_endpoints?: Readonly<Partial<Record<Scheme, string>>>;
  /**
   * Empty, like `password`, when the provider wants none. With both empty there is no login, as for
   * a provider that knows its users by their address.
   */
  readonly username: string;
  readonly password: string;
}

export interface ProviderTemplate {
  readonly id: string;
  readonly name: string;
  readonly schemes: ReadonlyArray<Scheme>;
  readonly rotating: EndpointTemplate;
  readonly sticky: EndpointTemplate | null;
  /** Ports the provider documents as open by default. Empty means unknown. */
  readonly documented_ports: ReadonlyArray<number>;
  readonly docs_url: string | null;
}

/**
 * Which pasted lines of a preset can ask for a country. Every part has the form `-key-value`. A preset
 * has one only where the provider documents that this works.
 */
interface LineFormat {
  /** The ID of the preset. */
  readonly preset: string;
  /** The first and last port of each range where the gateway reads the country in a login. */
  readonly ports: ReadonlyArray<ReadonlyArray<number>>;
  /**
   * The key that keeps one address. The provider keeps it also when the country changes, so each
   * country gets a session of its own.
   */
  readonly session: string;
  /** Keys that a country leaves alone. */
  readonly others: ReadonlyArray<string>;
}

export type SessionMode = "sticky" | "rotating";

/** One login that reaches many countries. */
export interface ProviderAccount {
  readonly template: ProviderTemplate;
  readonly scheme: Scheme;
  readonly username: string;
  readonly password: string;
  /** Fills `{port}`. */
  readonly port: number | null;
  readonly countries: ReadonlyArray<CountryCode>;
  readonly session: SessionMode;
}

export type TemplateErrorCode =
  | "unknown_placeholder"
  | "stray_brace"
  | "no_country"
  | "session_in_rotating"
  | "no_session_in_sticky"
  | "no_scheme"
  | "bad_endpoint"
  | "scheme_endpoint_not_offered"
  | "scheme_not_offered"
  | "port_missing"
  | "sticky_unsupported"
  | "no_countries"
  | "empty_id"
  | "empty_name"
  | "bad_documented_port"
  | "control_character"
  | "username_missing"
  | "duplicate_country";

const MESSAGES: Record<TemplateErrorCode, string> = {
  unknown_placeholder: "The template uses a placeholder that does not exist.",
  stray_brace: "The template has a { or } that is not part of a placeholder.",
  no_country: "The template needs {country} or {country_upper} in each of its forms.",
  session_in_rotating: "{session} belongs only in the sticky IP template.",
  no_session_in_sticky: "The sticky IP template needs {session} or its own endpoint.",
  no_scheme: "The template lists no proxy protocol.",
  bad_endpoint: "The endpoint must have the form host:port.",
  scheme_endpoint_not_offered:
    "The template lists a scheme endpoint for a protocol it does not offer.",
  scheme_not_offered: "The provider does not support this protocol.",
  port_missing: "This provider needs a port.",
  sticky_unsupported: "This provider does not support sticky IP.",
  no_countries: "Choose at least one country.",
  empty_id: "The template needs an ID.",
  empty_name: "The template needs a name.",
  bad_documented_port: "Documented ports must be between 1 and 65535.",
  control_character: "A template or login may not contain control characters.",
  username_missing: "This provider needs a username.",
  duplicate_country: "Each country may appear only once.",
};

function hasControl(text: string): boolean {
  // oxlint-disable-next-line no-control-regex -- finding control characters is the purpose
  return /[\u0000-\u001F\u007F]/.test(text);
}

/** The message never quotes a login. */
export class TemplateError extends Error {
  constructor(readonly code: TemplateErrorCode) {
    super(MESSAGES[code]);
  }
}

// TypeScript widens the strings in a JSON file. A test validates every preset.
// oxlint-disable-next-line typescript/no-unsafe-type-assertion
export const PROVIDER_PRESETS = presets as ReadonlyArray<ProviderTemplate>;

/** Eight decimal digits. Webshare wants digits, and IPRoyal wants exactly eight characters. */
export function randomSessionToken(): string {
  const [random = 0] = crypto.getRandomValues(new Uint32Array(1));
  return String(random % 100_000_000).padStart(8, "0");
}

export function validateTemplate(template: ProviderTemplate): void {
  if (template.id.trim() === "") {
    throw new TemplateError("empty_id");
  }
  if (template.name.trim() === "") {
    throw new TemplateError("empty_name");
  }
  if (
    hasControl(template.id) ||
    hasControl(template.name) ||
    (template.docs_url !== null && hasControl(template.docs_url))
  ) {
    throw new TemplateError("control_character");
  }
  if (template.documented_ports.some((port) => !Number.isInteger(port) || port < 1 || port > 65_535)) {
    throw new TemplateError("bad_documented_port");
  }
  if (template.schemes.length === 0) {
    throw new TemplateError("no_scheme");
  }
  const { schemes, rotating, sticky } = template;
  checkForm(rotating, schemes);
  if (formUses(rotating, "session")) {
    throw new TemplateError("session_in_rotating");
  }
  if (sticky) {
    checkForm(sticky, schemes);
    // Some providers sell sticky exits as separate ports, which need no token. Check every listed
    // scheme using canonical expanded endpoints so equivalent IPv6 forms cannot masquerade as distinct.
    const isToldApart = schemes.every((scheme) => {
      const endpoint = endpointFor(sticky, scheme);
      const hasSession = [endpoint, sticky.username, sticky.password].some((text) =>
        uses(text, "session"),
      );
      if (hasSession) {
        return true;
      }
      const rotatingEndpoint = endpointFor(rotating, scheme);
      return ["1", "2"].some((port) => {
        const a = expandEndpoint(endpoint, { ...PLAIN_VALUES, port });
        const b = expandEndpoint(rotatingEndpoint, { ...PLAIN_VALUES, port });
        return a.host !== b.host || a.port !== b.port;
      });
    });
    if (!isToldApart) {
      throw new TemplateError("no_session_in_sticky");
    }
  }
}

/**
 * Whether an account needs a username. The three `uses` functions look at both forms, and a
 * template that is not valid counts only as far as it can be read.
 */
export function usesUsername(template: ProviderTemplate): boolean {
  return templateUses(template, "username");
}

export function usesPassword(template: ProviderTemplate): boolean {
  return templateUses(template, "password");
}

export function usesPort(template: ProviderTemplate): boolean {
  return templateUses(template, "port");
}

/** Whether the selected session mode's template form requires `{port}`. */
export function usesPortFor(template: ProviderTemplate, session: SessionMode): boolean {
  const form = session === "sticky" ? template.sticky : template.rotating;
  return form !== null && formUses(form, "port");
}

/** Checks the template and that this account fills all of it. */
export function validateAccount(account: ProviderAccount): void {
  validateTemplate(account.template);
  if (!account.template.schemes.includes(account.scheme)) {
    throw new TemplateError("scheme_not_offered");
  }
  if (hasControl(account.username) || hasControl(account.password)) {
    throw new TemplateError("control_character");
  }
  if (account.countries.length === 0) {
    throw new TemplateError("no_countries");
  }
  if (new Set(account.countries).size !== account.countries.length) {
    throw new TemplateError("duplicate_country");
  }
  const form = account.session === "sticky" ? account.template.sticky : account.template.rotating;
  if (!form) {
    throw new TemplateError("sticky_unsupported");
  }
  if (account.username === "" && formUses(form, "username")) {
    throw new TemplateError("username_missing");
  }
  for (const country of account.countries) {
    resolveAccount(account, country, "00000000");
  }
}

export function resolveAccount(
  account: ProviderAccount,
  country: CountryCode,
  session: string,
): UpstreamProxy {
  const form = account.session === "sticky" ? account.template.sticky : account.template.rotating;
  if (!form) {
    throw new TemplateError("sticky_unsupported");
  }
  const { username, password, port, scheme } = account;
  const values = placeholders({ username, password, country, session, port });
  return {
    scheme,
    ...expandEndpoint(endpointFor(form, scheme), values),
    credentials: credentialsUnlessEmpty(expand(form.username, values), expand(form.password, values)),
  };
}

/** A pasted login that Ekorre understands in full. */
export interface ProviderLine {
  /** The country that the login names now. */
  readonly country: CountryCode | null;
  /** The same proxy with a login that asks for `country`. */
  ask(country: CountryCode): UpstreamProxy;
}

/**
 * `null` for every login with a part that the preset does not list, such as a city. A country beside
 * it could contradict it. Follows `ProviderLine` in Rust, and `fixtures/line-cases.json` holds both
 * to one behaviour.
 */
export function readProviderLine(proxy: UpstreamProxy): ProviderLine | null {
  const { scheme, host, port, credentials } = proxy;
  if (!credentials) {
    return null;
  }
  for (const format of lineFormats) {
    const template = PROVIDER_PRESETS.find(({ id }) => id === format.preset);
    const isOpen = format.ports.some(([first = 0, last = 0]) => first <= port && port <= last);
    if (template && isOpen && template.schemes.includes(scheme) && hasHost(template, host)) {
      const { rotating } = template;
      const parts = readUsername(credentials.username, rotating.username, format);
      return (
        parts && {
          country: parts.country,
          ask(country) {
            const values = placeholders({ username: parts.name, password: "", country, session: "", port: null });
            const others = parts.others.map(([key, value]) =>
              key === format.session ? `-${key}-${value}${country.toLowerCase()}` : `-${key}-${value}`,
            );
            const username = expand(rotating.username, values) + others.join("");
            return { ...proxy, credentials: { ...credentials, username } };
          },
        }
      );
    }
  }
  return null;
}

function hasHost({ rotating, sticky }: ProviderTemplate, host: string): boolean {
  const target = canonicalHost(host);
  const endpoints = [rotating, sticky].flatMap((form) => (form ? endpointsOf(form) : []));
  return endpoints.some((endpoint) => readEndpoint(endpoint)?.host === target);
}

interface UsernameParts {
  readonly name: string;
  readonly country: CountryCode | null;
  readonly others: ReadonlyArray<readonly [key: string, value: string]>;
}

function readUsername(username: string, template: string, format: LineFormat): UsernameParts | null {
  // As in "user-{username}-country-{country}": the prefix, the name, and the key of the country.
  const [prefix, , countryKey] = segments(template).map((part) => (typeof part === "string" ? part : ""));
  if (prefix === undefined || countryKey === undefined) {
    return null;
  }
  const hasPrefix = username.startsWith(prefix);
  const [name = "", ...rest] = (hasPrefix ? username.slice(prefix.length) : username).split("-");
  // Without the prefix the provider reads the whole username as a name.
  if (name === "" || rest.length % 2 !== 0 || (!hasPrefix && rest.length > 0)) {
    return null;
  }
  let country: CountryCode | null = null;
  const others = new Map<string, string>();
  for (let index = 0; index < rest.length; index += 2) {
    const [key = "", value = ""] = rest.slice(index, index + 2);
    // ASCII-only uppercasing so non-ASCII values like "ß" never expand to "SS".
    const code = /^[a-zA-Z]{2}$/.test(value) ? value.toUpperCase() : "";
    if (`-${key}-` === countryKey && country === null && isCountryCode(code)) {
      country = code;
    } else if ([format.session, ...format.others].includes(key) && value !== "" && !others.has(key)) {
      others.set(key, value);
    } else {
      return null;
    }
  }
  return { name, country, others: [...others] };
}

type Placeholder = "username" | "password" | "country" | "country_upper" | "session" | "port";
type Values = Readonly<Record<Placeholder, string | null>>;

function placeholders(from: {
  username: string;
  password: string;
  country: CountryCode;
  session: string;
  port: number | null;
}): Values {
  return {
    username: from.username,
    password: from.password,
    country: from.country.toLowerCase(),
    country_upper: from.country,
    session: from.session,
    port: from.port === null ? null : String(from.port),
  };
}

/** Real values are not known while a template is checked, so its endpoints are tried with these. */
const PLAIN_VALUES = placeholders({
  username: "user",
  password: "password",
  country: "SE",
  session: "00000000",
  port: 1,
});

/** Checks everything that both forms share. */
function checkForm(form: EndpointTemplate, schemes: ReadonlyArray<Scheme>): void {
  if (SCHEMES.some((scheme) => form.scheme_endpoints?.[scheme] !== undefined && !schemes.includes(scheme))) {
    throw new TemplateError("scheme_endpoint_not_offered");
  }
  for (const text of textsOf(form)) {
    if (hasControl(text)) {
      throw new TemplateError("control_character");
    }
    segments(text);
  }
  // One scheme at a time. An endpoint without the country would send that scheme's traffic out
  // anywhere, even if the endpoint that it replaces has one.
  for (const scheme of schemes) {
    const sent = [endpointFor(form, scheme), form.username, form.password];
    if (!sent.some((text) => uses(text, "country") || uses(text, "country_upper"))) {
      throw new TemplateError("no_country");
    }
  }
  for (const endpoint of endpointsOf(form)) {
    expandEndpoint(endpoint, PLAIN_VALUES);
  }
}

function endpointFor(form: EndpointTemplate, scheme: Scheme): string {
  return form.scheme_endpoints?.[scheme] ?? form.endpoint;
}

/** In the order of `SCHEMES`, as in Rust, so that both report the same error first. */
function endpointsOf(form: EndpointTemplate): Array<string> {
  return [form.endpoint, ...SCHEMES.flatMap((scheme) => form.scheme_endpoints?.[scheme] ?? [])];
}

function textsOf(form: EndpointTemplate): Array<string> {
  return [...endpointsOf(form), form.username, form.password];
}

function templateUses({ rotating, sticky }: ProviderTemplate, placeholder: Placeholder): boolean {
  return formUses(rotating, placeholder) || (sticky !== null && formUses(sticky, placeholder));
}

function formUses(form: EndpointTemplate, placeholder: Placeholder): boolean {
  return textsOf(form).some((text) => uses(text, placeholder));
}

/** False for a text that `segments` cannot read. */
function uses(template: string, placeholder: Placeholder): boolean {
  try {
    return segments(template).some(
      (segment) => typeof segment !== "string" && segment.placeholder === placeholder,
    );
  } catch (error) {
    if (error instanceof TemplateError) {
      return false;
    }
    throw error;
  }
}

/** One pass over the template, so a brace inside a value is never read as a placeholder. */
function expand(template: string, values: Values): string {
  return segments(template)
    .map((segment) => {
      if (typeof segment === "string") {
        return segment;
      }
      const value = values[segment.placeholder];
      if (value === null) {
        throw new TemplateError("port_missing");
      }
      return value;
    })
    .join("");
}

function expandEndpoint(template: string, values: Values): { host: string; port: number } {
  const endpoint = readEndpoint(expand(template, values));
  if (!endpoint) {
    throw new TemplateError("bad_endpoint");
  }
  return endpoint;
}

function segments(template: string): Array<string | { placeholder: Placeholder }> {
  // The capture group makes `split` return text and placeholder names by turns.
  return template.split(/\{([^{}]*)\}/).map((part, index) => {
    if (index % 2 === 0) {
      if (/[{}]/.test(part)) {
        throw new TemplateError("stray_brace");
      }
      return part;
    }
    if (!isPlaceholder(part)) {
      throw new TemplateError("unknown_placeholder");
    }
    return { placeholder: part };
  });
}

function isPlaceholder(name: string): name is Placeholder {
  return Object.hasOwn(PLAIN_VALUES, name);
}
