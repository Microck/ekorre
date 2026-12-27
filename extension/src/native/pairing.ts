/** Keeps the connection to the desktop app, and at most one lease on it. */

import type { CountryCode } from "../shared/countries.ts";
import { PROTOCOL_VERSION, readHostMessage } from "./protocol.ts";
import type {
  DesktopStatus,
  ExtensionMessage,
  ExtensionRequest,
  HostEvent,
  HostOutcome,
  Lease,
} from "./protocol.ts";

export type Link =
  /** Nothing has been tried yet, or nobody needs the desktop app now. */
  | { readonly state: "idle" }
  | { readonly state: "connecting" }
  | {
      readonly state: "paired";
      readonly desktop: DesktopStatus;
      readonly countries: ReadonlyArray<CountryCode>;
    }
  /** The app is missing, stopped or refused. Every lease is dead. */
  | { readonly state: "lost"; readonly reason: string };

export type LeaseState =
  | { readonly state: "none" }
  | { readonly state: "opening"; readonly country: CountryCode }
  | { readonly state: "open"; readonly lease: Lease }
  | { readonly state: "failed"; readonly country: CountryCode; readonly reason: string };

/** The part of `runtime.Port` in use. */
export interface NativePort {
  postMessage(message: ExtensionMessage): void;
  disconnect(): void;
  readonly onMessage: { addListener(listener: (message: unknown) => void): void };
  readonly onDisconnect: { addListener(listener: () => void): void };
}

interface Options {
  readonly connect: () => NativePort;
  /** Why the last port closed, in the browser's words. */
  readonly lastError: () => string | undefined;
  readonly onChange: () => void;
  readonly retryDelays?: ReadonlyArray<number>;
}

/** One port and the replies that it still owes. */
interface Session {
  readonly port: NativePort;
  readonly waiting: Map<number, (outcome: HostOutcome) => void>;
}

const RETRY_DELAYS = [2000, 5000, 15_000, 30_000, 60_000];
const NOT_INSTALLED =
  "Cannot reach the Ekorre desktop app. Check that it is installed and that the native host is set up in Ekorre Settings.";
const STOPPED = "The desktop app stopped.";

export class Pairing {
  #link: Link = { state: "idle" };
  #lease: LeaseState = { state: "none" };
  #leaseRequestId: number | null = null;
  #session: Session | null = null;
  /** Leases that ended while a reply was due. The news can overtake the reply that names them. */
  readonly #endedEarly = new Set<string>();
  #lastId = 0;
  #isWanted = false;
  #failures = 0;
  #retry: ReturnType<typeof setTimeout> | undefined;

  constructor(private readonly options: Options) {}

  get link(): Link {
    return this.#link;
  }

  get lease(): LeaseState {
    return this.#lease;
  }

  /** Connects while something needs the desktop app, and lets the host exit when nothing does. */
  want(isWanted: boolean): void {
    if (isWanted === this.#isWanted) {
      return;
    }
    this.#isWanted = isWanted;
    if (isWanted) {
      this.retryNow();
    } else {
      clearTimeout(this.#retry);
      this.#endSession({ state: "idle" });
    }
  }

  /** Skips what is left of the wait, because someone is looking or a page just failed to load. */
  retryNow(): void {
    // Someone needs the desktop app now, so the next waits are short again.
    this.#failures = 0;
    this.#tryAgain();
  }

  #tryAgain(): void {
    if (this.#isWanted && !this.#session) {
      this.#start();
    }
  }

  /** The app does not announce new countries, so the popup asks each time it opens. */
  refreshCountries(): void {
    if (this.#link.state === "paired") {
      this.#listCountries();
    }
  }

  /** Makes the one lease be for `country`, or closes it with `null`. */
  lend(country: CountryCode | null): void {
    if (this.#link.state !== "paired" || leaseCountry(this.#lease) === country) {
      return;
    }
    if (this.#lease.state === "open") {
      this.#send({ type: "close_lease", lease: this.#lease.lease.id }, () => {});
    }
    if (country === null) {
      this.#lease = { state: "none" };
      this.#leaseRequestId = null;
      return;
    }
    this.#lease = { state: "opening", country };
    let requestId: number | null = null;
    requestId = this.#send({ type: "open_lease", country }, (outcome) => {
      if (requestId !== null) {
        this.#takeLease(requestId, country, outcome);
      }
    });
    this.#leaseRequestId = requestId;
  }

  /**
   * Gives up a lease for `country` that was refused, or that looks open, so that the next `lend`
   * asks for a new one. The user would not press "Connect" again if it worked.
   */
  renew(country: CountryCode): void {
    if (this.#lease.state === "opening" || leaseCountry(this.#lease) !== country) {
      return;
    }
    if (this.#lease.state === "open") {
      this.#send({ type: "close_lease", lease: this.#lease.lease.id }, () => {});
    }
    this.#lease = { state: "none" };
    this.#leaseRequestId = null;
  }

  #start(): void {
    clearTimeout(this.#retry);
    let port: NativePort;
    try {
      port = this.options.connect();
    } catch {
      this.#lose(NOT_INSTALLED);
      return;
    }
    const session: Session = { port, waiting: new Map() };
    this.#session = session;
    // A message from a port that has been replaced says nothing about the current one.
    const ifCurrent = (action: () => void): void => {
      if (this.#session === session) {
        action();
      }
    };
    port.onMessage.addListener((message) => ifCurrent(() => this.#receive(session, message)));
    port.onDisconnect.addListener(() => {
      const error = this.options.lastError();
      const wasRunning = this.#link.state === "paired";
      ifCurrent(() => {
        this.#session = null;
        this.#lose(wasRunning || error === undefined ? STOPPED : NOT_INSTALLED);
      });
    });
    // A route that was blocked stays blocked while this runs, so keep the reason on screen.
    if (this.#link.state === "idle") {
      this.#change({ state: "connecting" });
    }
    this.#send({ type: "hello", protocol: PROTOCOL_VERSION }, (outcome) => {
      if ("error" in outcome) {
        this.#lose(outcome.error.message);
      } else if (outcome.ok.type === "welcome") {
        if (outcome.ok.protocol !== PROTOCOL_VERSION) {
          this.#lose("The desktop app and this extension have different versions. Update both.");
          return;
        }
        this.#failures = 0;
        this.#link = { state: "paired", desktop: outcome.ok.desktop, countries: [] };
        this.#listCountries();
        this.options.onChange();
      }
    });
  }

  #listCountries(): void {
    this.#send({ type: "list_countries" }, (outcome) => {
      if (this.#link.state === "paired" && "ok" in outcome && outcome.ok.type === "countries") {
        this.#change({ ...this.#link, countries: outcome.ok.countries });
      }
    });
  }

  #takeLease(requestId: number, country: CountryCode, outcome: HostOutcome): void {
    const isStillWanted =
      this.#lease.state === "opening" &&
      this.#leaseRequestId === requestId &&
      this.#lease.country === country;
    if ("error" in outcome) {
      if (isStillWanted) {
        this.#leaseRequestId = null;
        this.#lease = { state: "failed", country, reason: outcome.error.message };
        this.options.onChange();
      }
    } else if (outcome.ok.type === "lease") {
      const { lease } = outcome.ok;
      const endedEarly = this.#endedEarly.delete(lease.id);
      if (isStillWanted && lease.country === country) {
        this.#leaseRequestId = null;
        // After "none" the controller asks again.
        this.#lease = endedEarly ? { state: "none" } : { state: "open", lease };
        this.options.onChange();
      } else {
        this.#send({ type: "close_lease", lease: lease.id }, () => {});
      }
    }
  }

  #receive(session: Session, value: unknown): void {
    const message = readHostMessage(value);
    if (!message) {
      this.#lose("The desktop app and this extension have different versions. Update both.");
    } else if (message.kind === "event") {
      this.#handleEvent(message.event);
    } else {
      const reply = session.waiting.get(message.id);
      session.waiting.delete(message.id);
      reply?.(message.outcome);
    }
  }

  #handleEvent(event: HostEvent): void {
    if (event.type === "daemon_lost") {
      this.#lose(STOPPED);
    } else if (event.type === "lease_ended") {
      this.#endLease(event.lease);
    } else if (this.#link.state === "paired") {
      this.#change({ ...this.#link, desktop: event.desktop });
    }
  }

  /** The controller then blocks traffic and asks for a new lease, or shows why there is none. */
  #endLease(id: string): void {
    if (this.#lease.state === "open" && this.#lease.lease.id === id) {
      this.#lease = { state: "none" };
      this.options.onChange();
    } else if (this.#lease.state === "opening") {
      this.#endedEarly.add(id);
    }
  }

  #send(request: ExtensionRequest, reply: (outcome: HostOutcome) => void): number | null {
    if (!this.#session) {
      return null;
    }
    this.#lastId += 1;
    const id = this.#lastId;
    this.#session.waiting.set(id, reply);
    this.#session.port.postMessage({ id, request });
    return id;
  }

  /** Ends the session and tries again later. */
  #lose(reason: string): void {
    this.#endSession({ state: "lost", reason });
    if (this.#isWanted) {
      const delays = this.options.retryDelays ?? RETRY_DELAYS;
      const delay = delays[Math.min(this.#failures, delays.length - 1)];
      this.#failures += 1;
      clearTimeout(this.#retry);
      this.#retry = setTimeout(() => this.#tryAgain(), delay);
    }
  }

  #endSession(link: Link): void {
    const session = this.#session;
    this.#session = null;
    // Closing the port ends the host, and with it every lease.
    session?.port.disconnect();
    this.#lease = { state: "none" };
    this.#leaseRequestId = null;
    this.#endedEarly.clear();
    this.#change(link);
  }

  #change(link: Link): void {
    this.#link = link;
    this.options.onChange();
  }
}

function leaseCountry(lease: LeaseState): CountryCode | null {
  switch (lease.state) {
    case "none":
      return null;
    case "open":
      return lease.lease.country;
    case "opening":
    case "failed":
      return lease.country;
  }
}
