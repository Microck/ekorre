/** The value types of `ekorre-core`, under the names and spellings that its JSON uses. */

export const SCHEMES = ["http", "https", "socks4", "socks5"] as const;

/** `https` means TLS to the proxy itself. */
export type Scheme = (typeof SCHEMES)[number];

/** An empty password means that the user gave none. */
export interface Credentials {
  readonly username: string;
  readonly password: string;
}

/** `null` when both parts are empty, because then there is no login to send. */
export function credentialsUnlessEmpty(username: string, password: string): Credentials | null {
  return username === "" && password === "" ? null : { username, password };
}

/** A proxy that is ready to use. An IPv6 `host` has no brackets. */
export interface UpstreamProxy {
  readonly scheme: Scheme;
  readonly host: string;
  readonly port: number;
  readonly credentials: Credentials | null;
}

export function formatEndpoint(host: string, port: number): string {
  return host.includes(":") ? `[${host}]:${port}` : `${host}:${port}`;
}
