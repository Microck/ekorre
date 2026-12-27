/** Holds the state, and turns every change into a route, an icon and a view. */

import { ProxyAuth } from "./auth.ts";
import type { Answer, Challenge } from "./auth.ts";
import type { Command, Reply, View } from "./messages.ts";
import type { Pairing } from "./native/pairing.ts";
import type { Platform } from "./platform/platform.ts";
import { decide, isSameChoice, isSameRoute } from "./route.ts";
import type { Choice, Decision, Prepared, Route, Situation } from "./route.ts";
import { countryName } from "./shared/countries.ts";
import { TemplateError, randomSessionToken, readProviderLine } from "./shared/template.ts";
import { formatEndpoint } from "./shared/value.ts";
import {
  BackupError,
  EMPTY,
  addAccount,
  addProxies,
  readBackup,
  removeSource,
  resolveChoice,
  sessionKey,
  writeBackup,
} from "./store.ts";
import type { Inventory, Saved } from "./store.ts";

/** The browser's side of the controller, apart from the proxy itself. */
export interface Shell {
  load(): Promise<Saved>;
  save(saved: Saved): Promise<void>;
  /** Turns the WebRTC policy on or off, and says why if another party prevents it. */
  setWebRtcPolicy(policy: string | null): Promise<string | null>;
  coversPrivateWindows(): Promise<boolean>;
  /** Shows the state on the toolbar button. */
  showIcon(situation: Situation, title: string): Promise<void>;
  publish(view: View): void;
}

const DEAD: Route = { kind: "blocked" };

export class Controller {
  /** Settles once the first route is in place. */
  readonly ready: Promise<void>;
  readonly #auth = new ProxyAuth();
  #saved: Saved = EMPTY;
  #loaded = false;
  #route: Route = DEAD;
  #view: View | null = null;
  #isLoginRejected = false;
  #isPageOpen = false;
  /** Every update waits for the one before, so that an old route never lands on a new one. */
  #queue: Promise<void>;

  constructor(
    private readonly platform: Platform,
    private readonly pairing: Pairing,
    private readonly shell: Shell,
  ) {
    this.ready = this.#start();
    this.#queue = this.ready.catch(() => {});
  }

  get view(): View | null {
    return this.#view;
  }

  async #start(): Promise<void> {
    await this.#ensureLoaded();
    await this.#update();
  }

  async #ensureLoaded(): Promise<void> {
    if (!this.#loaded) {
      this.#saved = await this.shell.load();
      this.#loaded = true;
    }
  }

  /** Call it after anything that may change the route. */
  refresh(): Promise<void> {
    return this.#enqueue(async () => {
      await this.#ensureLoaded();
      await this.#update();
    });
  }

  async run(command: Command): Promise<Reply> {
    let reply: Reply = { type: "done" };
    await this.#enqueue(async () => {
      try {
        await this.#ensureLoaded();
        reply = await this.#run(command);
      } catch (error) {
        if (!(error instanceof BackupError || error instanceof TemplateError)) {
          throw error;
        }
        reply = { type: "failed", message: error.message };
      }
    });
    return reply;
  }

  /** The answer to a login prompt. Waits for the start, because a prompt can wake the browser up. */
  async answerChallenge(challenge: Challenge): Promise<Answer> {
    await this.ready.catch(() => {});
    const route = this.#route;
    let answer = this.#auth.answer(route, challenge);
    if (answer.kind === "login" && !this.platform.answersPrompts) {
      answer = { kind: "cancel", isRejected: true };
    }
    if (answer.kind === "login") {
      // Before the login goes out, so that a later choice already knows about it.
      await this.platform.noteLogin(route, true);
    } else if (answer.kind === "cancel" && answer.isRejected) {
      await this.platform.noteLogin(route, false);
      if (isSameRoute(route, this.#route)) {
        this.#isLoginRejected = true;
        void this.refresh();
      }
    }
    return answer;
  }

  /** The browser forgets logins when it closes, so sessions and gateways are free again. */
  browserStarted(): Promise<void> {
    return this.#enqueue(async () => {
      await this.platform.browserStarted();
      await this.#save({ ...this.#saved, sessions: {} });
      await this.#update();
    });
  }

  #enqueue(action: () => Promise<void>): Promise<void> {
    const result = this.#queue.then(action);
    // One failure must not stop the updates after it.
    this.#queue = result.catch(() => {});
    return result;
  }

  async #save(saved: Saved): Promise<void> {
    await this.shell.save(saved);
    this.#saved = saved;
  }

  async #run(command: Command): Promise<Reply> {
    const saved = this.#saved;
    switch (command.type) {
      case "turn_on":
        // The button is also how a user tries again.
        if (command.choice.via === "desktop") {
          this.pairing.renew(command.choice.country);
        }
        this.pairing.retryNow();
        this.#isLoginRejected = false;
        await this.#save({ ...this.#endSessions(command.choice), choice: command.choice, isOn: true });
        break;
      case "turn_off":
        await this.#save({ ...this.#endSessions(null), isOn: false });
        break;
      case "block_webrtc":
        await this.#save({ ...saved, blockWebRtc: command.isOn });
        break;
      case "add_proxies": {
        const { saved: next, added } = addProxies(saved, command);
        await this.#save(next);
        await this.#update();
        return { type: "added", count: added };
      }
      case "add_account":
        await this.#save(addAccount(saved, command.account));
        break;
      case "remove_source":
        await this.#save(removeSource(saved, command.id));
        break;
      case "backup":
        return { type: "backup", text: writeBackup(saved) };
      case "restore": {
        const inventory: Inventory = readBackup(command.text);
        await this.#save({ ...saved, ...inventory });
        break;
      }
    }
    await this.#update();
    return { type: "done" };
  }

  /** A sticky address lasts until the user disconnects or picks another country. */
  #endSessions(next: Choice | null): Saved {
    const isSame = isSameChoice(this.#saved.choice, next);
    return this.platform.keepsSessions || isSame ? this.#saved : { ...this.#saved, sessions: {} };
  }

  async #update(): Promise<void> {
    const { choice, isOn } = this.#saved;
    const active = isOn ? choice : null;
    this.#keepPairing(active);
    const own = active?.via === "own" ? await this.#prepareOwn(active) : null;
    const { link, lease } = this.pairing;
    const { leaseScheme } = this.platform;
    const decision = decide({ choice: active, own, link, lease, leaseScheme });
    if (!isSameRoute(this.#route, decision.route)) {
      this.#isLoginRejected = false;
    }
    // Login prompts for the new route can come before `apply` returns, but roll back on throw
    // so `#route` stays aligned with what the platform actually applied.
    const previous = this.#route;
    this.#route = decision.route;
    try {
      await this.platform.apply(decision.route);
    } catch (error) {
      this.#route = previous;
      throw error;
    }
    // After the route, so that the old port stays open for as long as traffic uses it.
    this.pairing.lend(decision.lend);
    await this.#show(decision);
  }

  /** The popup shows what the desktop app offers, so it needs the connection too. */
  setPageOpen(isOpen: boolean): Promise<void> {
    this.#isPageOpen = isOpen;
    if (isOpen) {
      this.pairing.retryNow();
      this.pairing.refreshCountries();
    }
    return this.refresh();
  }

  #keepPairing(active: Choice | null): void {
    this.pairing.want(this.#isPageOpen || active?.via === "desktop");
  }

  async #prepareOwn(choice: Extract<Choice, { via: "own" }>): Promise<Prepared> {
    const { country, source } = choice;
    const account = this.#saved.accounts.find(({ id }) => id === source);
    if (account && country) {
      const key = sessionKey(account.id, country);
      if (this.#saved.sessions[key] === undefined) {
        const sessions = { ...this.#saved.sessions, [key]: randomSessionToken() };
        await this.#save({ ...this.#saved, sessions });
      }
    }
    const proxy = resolveChoice(this.#saved, choice);
    return "problem" in proxy ? proxy : this.platform.prepare(proxy);
  }

  async #show({ route, situation: wanted }: Decision): Promise<void> {
    const conflict = route.kind === "direct" ? null : await this.platform.conflict();
    const situation: Situation =
      conflict === null ? wanted : { kind: "unprotected", reason: conflict };
    const { choice, blockWebRtc, proxies, accounts } = this.#saved;
    // With a direct route the browser has nothing to hide from WebRTC.
    const policy = blockWebRtc && route.kind !== "direct" ? this.platform.webRtcPolicy : null;
    const { link } = this.pairing;
    this.#view = {
      situation,
      choice,
      desktopCountries: link.state === "paired" ? link.countries : null,
      sources: [
        ...accounts.map(({ id, template, scheme, username, countries }) => ({
          id,
          label: template.name,
          isAccount: true,
          scheme,
          username,
          countries,
          asksForCountry: false,
        })),
        ...proxies.map((proxy) => {
          const { id, scheme, host, port, credentials } = proxy;
          const line = readProviderLine(proxy);
          const country = proxy.country ?? line?.country;
          return {
            id,
            label: formatEndpoint(host, port),
            isAccount: false,
            scheme,
            username: credentials?.username ?? null,
            countries: country ? [country] : [],
            asksForCountry: line !== null,
          };
        }),
      ],
      blockWebRtc,
      webRtcProblem: await this.shell.setWebRtcPolicy(policy),
      isLoginRejected: this.#isLoginRejected,
      coversPrivateWindows: await this.shell.coversPrivateWindows(),
    };
    await this.shell.showIcon(situation, title(this.#view));
    this.shell.publish(this.#view);
  }
}

/** The tooltip of the toolbar button. */
function title({ situation, choice, isLoginRejected }: View): string {
  const place = choice?.country ? countryName(choice.country) : "your proxy";
  switch (situation.kind) {
    case "off":
      return "Ekorre: Disconnected";
    case "connecting":
      return `Ekorre: Connecting to ${place}`;
    case "connected":
      return isLoginRejected ? "Ekorre: Login failed" : `Ekorre: Connected to ${place}`;
    case "desktop":
      return `Ekorre: Connected via desktop app (${situation.seen ? countryName(situation.seen) : place})`;
    case "blocked":
      return `Ekorre: Blocked. ${situation.reason}`;
    case "unprotected":
      return `Ekorre: Not protected. ${situation.reason}`;
  }
}
