/** In-memory stand-ins for the browser and the desktop app. */

import { Controller } from "../src/controller.ts";
import type { Shell } from "../src/controller.ts";
import type { View } from "../src/messages.ts";
import { Pairing } from "../src/native/pairing.ts";
import type { NativePort } from "../src/native/pairing.ts";
import type {
  DesktopStatus,
  ExtensionMessage,
  HostEvent,
  HostOutcome,
  Lease,
} from "../src/native/protocol.ts";
import type { Store, StoredItems } from "../src/platform/chromium.ts";
import type { Platform } from "../src/platform/platform.ts";
import type { Route } from "../src/route.ts";
import type { CountryCode } from "../src/shared/countries.ts";
import { EMPTY } from "../src/store.ts";
import type { Saved } from "../src/store.ts";

export const CONNECTED_SE: DesktopStatus = { protection: "full_device", country: "SE" };
export const DISCONNECTED: DesktopStatus = { protection: "none", country: null };

/** Plays `ekorre-nmh` and the daemon behind it. */
export class FakeDesktop {
  desktop: DesktopStatus = DISCONNECTED;
  countries: Array<CountryCode> = ["DE", "SE"];
  isInstalled = true;
  isServiceRunning = true;
  /** Holds back replies to `open_lease` until `release`. */
  holdsLeases = false;
  /** Ends the next lease before the reply that hands it over, as two threads can. */
  endsNextLeaseEarly = false;
  readonly received: Array<ExtensionMessage> = [];
  readonly openLeases = new Map<string, Lease>();
  ports = 0;
  #held: Array<() => void> = [];
  #listeners: { message: (message: unknown) => void; disconnect: () => void } | null = null;
  #nextPort = 40_000;

  connect(): NativePort {
    this.ports += 1;
    const listeners = { message: (_: unknown): void => {}, disconnect: (): void => {} };
    this.#listeners = listeners;
    if (!this.isInstalled) {
      queueMicrotask(() => listeners.disconnect());
    }
    return {
      postMessage: (message) => {
        this.received.push(message);
        if (this.isInstalled) {
          queueMicrotask(() => this.#answer(message, listeners.message));
        }
      },
      // As in a browser, the side that calls `disconnect` hears nothing.
      disconnect: () => this.#forget(),
      onMessage: { addListener: (listener) => (listeners.message = listener) },
      onDisconnect: { addListener: (listener) => (listeners.disconnect = listener) },
    };
  }

  emit(event: HostEvent): void {
    this.#listeners?.message({ kind: "event", event });
  }

  setDesktop(desktop: DesktopStatus): void {
    this.desktop = desktop;
    this.emit({ type: "desktop_changed", desktop });
  }

  /** Someone removes the proxy behind every port, or gives it another country. */
  endLeases(): void {
    const ended = [...this.openLeases.keys()];
    this.openLeases.clear();
    for (const lease of ended) {
      this.emit({ type: "lease_ended", lease });
    }
  }

  /** The host process ends, for example because someone killed it. */
  crash(): void {
    const listeners = this.#listeners;
    this.#forget();
    listeners?.disconnect();
  }

  release(): void {
    for (const answer of this.#held.splice(0)) {
      answer();
    }
  }

  releaseOne(): void {
    this.#held.shift()?.();
  }

  #forget(): void {
    this.#listeners = null;
    this.openLeases.clear();
  }

  #answer({ id, request }: ExtensionMessage, send: (message: unknown) => void): void {
    const reply = (outcome: HostOutcome): void => send({ kind: "response", id, outcome });
    if (!this.isServiceRunning) {
      const message = "The Ekorre desktop service is not running.";
      reply({ error: { code: "internal", message } });
      return;
    }
    switch (request.type) {
      case "hello":
        reply({ ok: { type: "welcome", protocol: 1, desktop: this.desktop } });
        break;
      case "list_countries":
        reply({ ok: { type: "countries", countries: this.countries } });
        break;
      case "open_lease": {
        const answer = (): void => {
          const outcome = this.#lend(request.country);
          if (this.endsNextLeaseEarly) {
            this.endsNextLeaseEarly = false;
            this.endLeases();
          }
          reply(outcome);
        };
        if (this.holdsLeases) {
          this.#held.push(answer);
        } else {
          answer();
        }
        break;
      }
      case "close_lease":
        this.openLeases.delete(request.lease);
        reply({ ok: { type: "done" } });
        break;
    }
  }

  #lend(country: CountryCode): HostOutcome {
    if (!this.countries.includes(country)) {
      return { error: { code: "no_proxy_for_country", message: "No proxy is set up." } };
    }
    this.#nextPort += 1;
    const lease: Lease = {
      id: `lease-${this.#nextPort}`,
      country,
      host: "127.0.0.1",
      port: this.#nextPort,
      username: `u${this.#nextPort}`,
      password: `p${this.#nextPort}`,
    };
    this.openLeases.set(lease.id, lease);
    return { ok: { type: "lease", lease } };
  }
}

/** Extension storage in memory. As in a browser, other code runs between a read and a write. */
export class MemoryStore implements Store {
  #items: StoredItems = {};

  async get(): Promise<StoredItems> {
    await Bun.sleep(1);
    return structuredClone(this.#items);
  }

  async set(items: StoredItems): Promise<void> {
    await Bun.sleep(1);
    this.#items = { ...this.#items, ...structuredClone(items) };
  }
}

/** Records every route in the order that the browser gets them. */
export class FakePlatform implements Platform {
  readonly routes: Array<Route> = [];
  readonly leaseScheme = "http";
  answersPrompts = true;
  readonly keepsSessions = false;
  readonly webRtcPolicy = "disable_non_proxied_udp";
  conflictReason: string | null = null;
  prepare: Platform["prepare"] = async ({ scheme, host, port, credentials: login }) => ({
    route: { kind: "proxy", scheme, host, port, login },
  });

  get route(): Route | undefined {
    return this.routes.at(-1);
  }

  async apply(route: Route): Promise<void> {
    this.routes.push(route);
  }

  async conflict(): Promise<string | null> {
    return this.conflictReason;
  }

  async noteLogin(): Promise<void> {}

  async browserStarted(): Promise<void> {}
}

export interface World {
  readonly desktop: FakeDesktop;
  readonly platform: FakePlatform;
  readonly controller: Controller;
  readonly icons: Array<string>;
  readonly policies: Array<string | null>;
  saved(): Saved;
  view(): View;
  settle(): Promise<void>;
}

export async function startWorld(saved: Partial<Saved> = {}, setUp?: (desktop: FakeDesktop) => void): Promise<World> {
  let stored: Saved = { ...EMPTY, ...saved };
  const desktop = new FakeDesktop();
  setUp?.(desktop);
  const platform = new FakePlatform();
  const icons: Array<string> = [];
  const policies: Array<string | null> = [];
  const shell: Shell = {
    load: async () => stored,
    save: async (next) => {
      stored = next;
    },
    setWebRtcPolicy: async (policy) => {
      policies.push(policy);
      return null;
    },
    coversPrivateWindows: async () => true,
    showIcon: async (situation) => {
      icons.push(situation.kind);
    },
    publish: () => {},
  };
  const pairing = new Pairing({
    connect: () => desktop.connect(),
    lastError: () => (desktop.isInstalled ? undefined : "Specified native messaging host not found."),
    onChange: () => void controller.refresh(),
    retryDelays: [1],
  });
  const controller: Controller = new Controller(platform, pairing, shell);
  await controller.ready;
  const world: World = {
    desktop,
    platform,
    controller,
    icons,
    policies,
    saved: () => stored,
    view: () => controller.view as View,
    // Long enough for a retry after 1 ms and everything that follows from it.
    settle: () => Bun.sleep(8),
  };
  await world.settle();
  return world;
}
