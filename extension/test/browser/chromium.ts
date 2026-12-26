/**
 * The built extension in a real Chromium, paired through the real `ekorre-nmh` with the real
 * `ekorred-dev`. `scripts/test-e2e.sh chromium` builds everything and runs this.
 *
 * `CHROMIUM` names another browser binary, `SHOTS` a folder for screenshots of the pages, and
 * `EKORRE_PROGRAMS` another folder with debug builds.
 */

import { strict as assert } from "node:assert";
import { mkdir, mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import theme from "../../../assets/theme.json";
import { Desktop, NATIVE_HOST, recordHost, startProxy, startWebsite, until } from "./servers.ts";

const EXTENSION_ID = "leeikoohafhcndfghgilapfkkdagofgi";
const folder = await mkdtemp(join(tmpdir(), "ekorre-chromium-"));
// Chrome's own folder, so that the browser finds what `ekorre-nmh install` writes for Chrome.
const profile = join(folder, ".config/google-chrome");
const desktop = new Desktop(folder);
const website = await startWebsite();
const site = (path: string): string => `http://site.example:${website.port}/${path}`;

const install = Bun.spawnSync([NATIVE_HOST, "install", "--browser", "chrome"], {
  env: desktop.environment,
});
assert.equal(install.exitCode, 0, install.stdout.toString());
const host = await recordHost(join(profile, "NativeMessagingHosts/dev.micr.ekorre.json"), folder);

type Result = Record<string, any>;

/** A browser under the DevTools protocol, over the two pipes that Chromium opens for it. */
class Browser {
  #lastId = 0;
  readonly #waiting = new Map<number, (message: Result) => void>();
  readonly #process: Bun.Subprocess;
  readonly #input: Bun.FileSink;

  constructor(url: string) {
    this.#process = Bun.spawn(
      [
        process.env["CHROMIUM"] ?? "chromium",
        "--headless=new",
        "--no-sandbox",
        "--disable-gpu",
        "--no-first-run",
        `--user-data-dir=${profile}`,
        "--remote-debugging-pipe",
        // Allows `Extensions.loadUnpacked`.
        "--enable-unsafe-extension-debugging",
        // Every name leads here, so a request without a proxy reaches the website and is seen.
        "--host-resolver-rules=MAP * 127.0.0.1",
        "--ignore-certificate-errors",
        // The default of 600 px would cut the popup off, as no real screen does.
        "--screen-info={1280x720}",
        url,
      ],
      {
        env: desktop.environment,
        stdio: ["ignore", "ignore", Bun.file(join(folder, "stderr.log")), "pipe", "pipe"],
      },
    );
    this.#input = Bun.file(this.#process.stdio[3] as number).writer();
    void this.#read(Bun.file(this.#process.stdio[4] as number).stream());
  }

  async #read(stream: ReadableStream<Uint8Array>): Promise<void> {
    const decoder = new TextDecoder();
    let buffered = "";
    for await (const chunk of stream) {
      const messages = (buffered + decoder.decode(chunk, { stream: true })).split("\0");
      buffered = messages.pop() ?? "";
      for (const text of messages) {
        const message = JSON.parse(text) as Result;
        this.#waiting.get(message["id"])?.(message);
      }
    }
  }

  async send(method: string, params: Result = {}, sessionId?: string): Promise<Result> {
    this.#lastId += 1;
    const id = this.#lastId;
    const reply = new Promise<Result>((resolve) => this.#waiting.set(id, resolve));
    this.#input.write(`${JSON.stringify({ id, method, params, sessionId })}\0`);
    await this.#input.flush();
    const { error, result } = await reply;
    assert(!error, `${method}: ${JSON.stringify(error)}`);
    return result;
  }

  async targets(): Promise<Array<Result>> {
    return (await this.send("Target.getTargets"))["targetInfos"];
  }

  async open(url: string): Promise<Page> {
    const { targetId } = await this.send("Target.createTarget", { url });
    const { sessionId } = await this.send("Target.attachToTarget", { targetId, flatten: true });
    return new Page(this, sessionId);
  }

  async #serviceWorker(): Promise<Result | undefined> {
    return (await this.targets()).find(
      ({ type, url }) => type === "service_worker" && url.includes(EXTENSION_ID),
    );
  }

  /** Presses the toolbar button, which shows the popup in a window that fits itself to the page. */
  async openPopup(): Promise<Page> {
    const worker = await this.#serviceWorker();
    assert(worker, "the service worker runs");
    const { sessionId } = await this.send("Target.attachToTarget", {
      targetId: worker["targetId"],
      flatten: true,
    });
    const known = new Set((await this.targets()).map(({ targetId }) => targetId));
    await new Page(this, sessionId).run(
      "chrome.windows.getLastFocused().then(({ id }) => chrome.action.openPopup({ windowId: id }))",
    );
    // An attached debugger would keep the worker alive.
    await this.send("Target.detachFromTarget", { sessionId });
    let opened: Result | undefined;
    await until("the popup opens", async () => {
      opened = (await this.targets()).find(
        ({ targetId, url }) => !known.has(targetId) && url.endsWith("/popup.html"),
      );
      return opened;
    });
    const attached = await this.send("Target.attachToTarget", {
      targetId: opened?.["targetId"],
      flatten: true,
    });
    return new Page(this, attached["sessionId"]);
  }

  async stopServiceWorker(): Promise<void> {
    const worker = await this.#serviceWorker();
    assert(worker, "the service worker runs");
    await this.send("Target.closeTarget", { targetId: worker["targetId"] });
    await until("the service worker stops", async () => !(await this.#serviceWorker()));
  }

  /** As "Load unpacked" does, but only until the browser ends. See `keepInstalled`. */
  async install(): Promise<void> {
    const path = join(import.meta.dir, "../../dist/chromium");
    const { id } = await this.send("Extensions.loadUnpacked", { path });
    assert.equal(id, EXTENSION_ID);
  }

  async quit(): Promise<void> {
    await this.send("Browser.close").catch(() => {});
    await this.#process.exited;
  }
}

/**
 * Chromium forgets an extension from DevTools or the command line when it ends. One that a person
 * installed keeps its proxy setting and its listeners, and those decide what the first page of the
 * next start does. This clears the mark that makes the difference, while the browser is not running.
 */
async function keepInstalled(): Promise<void> {
  const TEMPORARY = 1 << 15;
  const file = join(profile, "Default/Preferences");
  const preferences = (await Bun.file(file).json()) as Result;
  const entry = preferences["extensions"].settings[EXTENSION_ID];
  assert(entry.creation_flags & TEMPORARY, "this Chromium marks temporary extensions in another way");
  entry.creation_flags &= ~TEMPORARY;
  await Bun.write(file, JSON.stringify(preferences));
}

class Page {
  constructor(
    readonly browser: Browser,
    readonly session: string,
  ) {}

  async run<T>(expression: string): Promise<T> {
    const { result, exceptionDetails } = await this.browser.send(
      "Runtime.evaluate",
      { expression, awaitPromise: true, returnByValue: true },
      this.session,
    );
    assert(!exceptionDetails, JSON.stringify(exceptionDetails));
    return result.value;
  }

  /** The text of a page, or the network error that it ended in. */
  async visit(url: string): Promise<string> {
    const { errorText } = await this.browser.send("Page.navigate", { url }, this.session);
    if (errorText) {
      return errorText;
    }
    await until("the page loads", () => this.run("document.readyState === 'complete'"));
    return this.run("document.body.innerText");
  }

  async shot(name: string, width: number, height: number): Promise<void> {
    const shots = process.env["SHOTS"];
    if (!shots) {
      return;
    }
    await mkdir(shots, { recursive: true });
    const metrics = { width, height, deviceScaleFactor: 2, mobile: false };
    await this.browser.send("Emulation.setDeviceMetricsOverride", metrics, this.session);
    const { data } = await this.browser.send("Page.captureScreenshot", {}, this.session);
    await Bun.write(join(shots, `${name}.png`), Buffer.from(data, "base64"));
  }

  async close(): Promise<void> {
    await this.browser.send("Page.close", {}, this.session);
  }
}

// Without it, Chromium turns unpacked extensions off when it starts again.
await Bun.write(
  join(profile, "Default/Preferences"),
  JSON.stringify({ extensions: { ui: { developer_mode: true } } }),
);
let browser = new Browser("about:blank");
let popup: Page;
let tab: Page;

const popupReady = (page: Page): Promise<void> =>
  until("the popup shows a state and the map", () =>
    page.run("Boolean(document.querySelector('#title')?.textContent && document.querySelector('.map'))"));

async function openPages(): Promise<void> {
  popup = await browser.open(`chrome-extension://${EXTENSION_ID}/popup.html`);
  tab = await browser.open("about:blank");
  await popupReady(popup);
}

interface Shown {
  title: string;
  place: string;
  address: string;
  details: string;
  logo: string;
}
const shown = (): Promise<Shown> =>
  popup.run(`(() => {
    const text = (id) => document.getElementById(id)?.textContent;
    const logo = document.getElementById("logo")?.src.split("/").pop();
    return { title: text("title"), place: text("place"), address: text("address"), details: text("details"), logo };
  })()`);

/** Uses the popup as a person does: open the list, then press an entry. */
async function connectTo(label: string, note = ""): Promise<void> {
  await popup.run("document.getElementById('switch').click()");
  const entry = `[...document.querySelectorAll(".entry")].find((e) =>
    e.querySelector(".name").textContent === ${JSON.stringify(label)} && e.querySelector(".note").textContent === ${JSON.stringify(note)})`;
  await until(`${label} is in the list`, () => popup.run(`Boolean(${entry})`));
  await popup.run(`${entry}.click()`);
  assert.equal(await popup.run("document.getElementById('countries').hidden"), true);
}
const waitFor = async (title: string, address?: string): Promise<Shown> => {
  await until(title, async () => {
    const now = await shown();
    return now.title === title && (address === undefined || now.address === address);
  }).catch(async () => {
    throw new Error(`no ${title} ${address ?? ""}, but ${JSON.stringify(await shown())}`);
  });
  return shown();
};

async function waitForPlace(place: string): Promise<void> {
  await until(place, async () => (await shown()).place === place).catch(async () => {
    throw new Error(`no ${place}, but ${JSON.stringify(await shown())}`);
  });
}

/** Opens the real popup, and proves that all of it is in view. Chromium allows 600 px at most. */
async function measurePopup(state: string): Promise<void> {
  const real = await browser.openPopup();
  await popupReady(real);
  // The window follows the page a moment later.
  await until(`the popup with ${state} has its size`, () => real.run("innerHeight === 540"));
  const size = await real.run<Result>(`(() => {
    const { scrollWidth, scrollHeight } = document.documentElement;
    const words = document.querySelector(".words");
    const buttons = [...document.querySelectorAll(".actions button")].filter((b) => b.checkVisibility());
    return {
      window: [innerWidth, innerHeight],
      page: [scrollWidth, scrollHeight],
      hiddenWords: words.scrollHeight - words.clientHeight,
      lastButton: Math.max(...buttons.map((b) => b.getBoundingClientRect().bottom)),
      fonts: [...document.fonts].filter(({ status }) => status === "loaded").length > 0,
    };
  })()`);
  console.log(`    ${state}: popup ${size["window"].join(" x ")}, page ${size["page"].join(" x ")}`);
  const expected = { window: [340, 540], page: [340, 540], hiddenWords: 0, lastButton: 511, fonts: true };
  assert.deepEqual(size, expected, state);
  await real.close();
}

/** The colour of the ring round the squirrel, and the country that is lit on the map. */
const onMap = (): Promise<{ ring: string; country: string | null; head: string }> =>
  popup.run(`(() => {
    const canvas = document.getElementById("canvas");
    return {
      ring: getComputedStyle(canvas).getPropertyValue("--status-indicator"),
      country: canvas.querySelector(".map [data-on]")?.id ?? null,
      head: canvas.querySelector(".disc img").src.split("/").pop(),
    };
  })()`);

async function check(name: string, action: () => Promise<void>): Promise<void> {
  const start = performance.now();
  await action();
  console.log(`ok  ${name} (${Math.round(performance.now() - start)} ms)`);
}

/** Runs `action` and proves that no request reached the website without a proxy. */
async function withoutLeak(action: () => Promise<void>): Promise<void> {
  website.directHits.length = 0;
  await action();
  await Bun.sleep(100);
  assert.deepEqual(website.directHits, [], "a request went out without a proxy");
}

const MASKED = "ekorre-on-small.svg";
const UNMASKED = "ekorre-off-small.svg";
const RED = theme.color.danger.indicator.hex;
const GREEN = theme.color.success.indicator.hex;

let refusesOnce = false;
const gateway = await startProxy((username, password) => {
  const isRefused = refusesOnce;
  refusesOnce &&= username === null;
  return !isRefused && Boolean(username) && password === "s3cret";
}, website.tlsPort);
/** The proxies of the desktop app. The extension never learns their logins. */
const exits = await startProxy((_, password) => password === "d3sktop", website.tlsPort);
const TEMPLATE = {
  id: "custom",
  name: "Gate",
  schemes: ["http"],
  rotating: {
    endpoint: `gate.example.com:${gateway.port}`,
    username: "{username}-{country}",
    password: "{password}",
  },
  sticky: null,
  documented_ports: [],
  docs_url: null,
};

try {
  await browser.install();
  await openPages();

  await check("while off, requests go direct and the website sees them", async () => {
    assert.equal(await tab.visit(site("off")), "direct");
    assert(website.directHits.includes("/off"));
    assert.deepEqual(await shown(), {
      title: "Disconnected",
      place: "",
      address: "",
      details: "Import proxies, or start the desktop app.",
      logo: UNMASKED,
    });
    await popup.shot("popup-empty", 340, 540);
    await measurePopup("no proxies");
  });

  await check("the options page imports a list and adds an account", async () => {
    const options = await browser.open(`chrome-extension://${EXTENSION_ID}/options.html`);
    const list = `127.0.0.1:${gateway.port}:alice:s3cret\nsocks5://bob:s3cret@203.0.113.9:1080\nnonsense`;
    await until("the form is ready", () => options.run("document.forms.length === 2 && document.querySelector('#import [value=socks5]')"));
    await options.run(`(() => {
      const text = document.querySelector("#import textarea");
      text.value = ${JSON.stringify(list)};
      text.dispatchEvent(new Event("input"));
    })()`);
    assert.equal(await options.run("document.querySelectorAll('#preview li').length"), 3);
    assert(!(await options.run<string>("document.querySelector('#preview').innerText")).includes("s3cret"));
    await options.shot("options", 900, 2000);
    await options.run("document.querySelector('#import [type=submit]').click()");
    await until("the list is saved", () =>
      options.run("document.querySelector('#import .result').textContent === 'Added 2 proxies.'"));
    await options.run(`(() => {
      const form = document.forms.account;
      const set = (name, value, event) => {
        form.elements[name].value = value;
        form.elements[name].dispatchEvent(new Event(event));
      };
      form.querySelector("[value=custom]").click();
      const shown = () => ["username", "password", "port"].filter((name) => {
        const { offsetParent, required } = form.elements[name];
        if (required !== (offsetParent !== null)) {
          throw new Error(name + " is required and hidden, or shown and optional");
        }
        return required;
      }).join();
      const byAddress = { endpoint: "{country}.example.com:{port}", username: "", password: "" };
      const keyOnly = { endpoint: "example.com:80", username: "{username}-{country}", password: "" };
      window.shownFields = [byAddress, keyOnly].map((rotating) => {
        set("template", JSON.stringify({ ...${JSON.stringify(TEMPLATE)}, rotating }), "input");
        return shown();
      });
      set("template", "{", "input");
      window.shownFields.push(shown());
      set("template", ${JSON.stringify(JSON.stringify(TEMPLATE))}, "input");
      form.elements.username.value = "carol";
      form.elements.password.value = "s3cret";
      form.elements.countries.value = "se, de, fr";
      form.querySelector("[type=submit]").click();
    })()`);
    await until("the account is saved", () =>
      options.run("document.querySelector('#account .result').textContent === 'Added Gate.'"));
    // A provider that knows the address, one with a key alone, and then a half-typed template.
    assert.deepEqual(await options.run("window.shownFields"), ["port", "username", "username"]);
    // Without a login the form still submits, and drops what was typed for another provider.
    await options.run(`(() => {
      const form = document.forms.account;
      form.elements.username.value = "stale";
      form.elements.password.value = "s3cret";
      form.querySelector("[value=custom]").click();
      const template = ${JSON.stringify(TEMPLATE)};
      template.name = "By address";
      template.rotating = { endpoint: "{country}.example.com:80", username: "", password: "" };
      form.elements.template.value = JSON.stringify(template);
      form.elements.template.dispatchEvent(new Event("input"));
      form.elements.countries.value = "no";
      form.querySelector("[type=submit]").click();
    })()`);
    await until("the account without a login is saved", () =>
      options.run("document.querySelector('#account .result').textContent === 'Added By address.'"));
    const remove = `document.querySelector('[aria-label="Remove By address"]')`;
    await until("it is in the list", () => options.run(`Boolean(${remove})`));
    assert.equal(await options.run(`${remove}.closest("li").querySelector(".caption").textContent`), "HTTP, Norway");
    await options.run(`${remove}.click()`);
    await until("it is gone", () => options.run(`!${remove}`));
    await options.close();
  });

  await check("a proxy with a login carries the traffic", () =>
    withoutLeak(async () => {
      await connectTo(`127.0.0.1:${gateway.port}`, "Country not set");
      const { place, address, logo } = await waitFor("Connected");
      assert.deepEqual([place, address, logo], [`127.0.0.1:${gateway.port}`, "Country not set", MASKED]);
      assert.equal(await tab.visit(site("own")), "via alice");
      assert.equal(await tab.visit("https://secure.example/"), "secure");
      assert(gateway.served.includes("alice secure.example:443"));
      // The login is for the proxy, and the website must not see it.
      const seen = website.tunnelled.flatMap((headers) => [...headers.keys()]);
      assert(seen.includes("host") && !seen.some((name) => name.startsWith("proxy-")), seen.join());
      const policy = "new Promise((r) => chrome.privacy.network.webRTCIPHandlingPolicy.get({}, r)).then((d) => d.value)";
      assert.equal(await popup.run(policy), "disable_non_proxied_udp");
    }));

  await check("two countries of one gateway use their own logins, and a third is refused", () =>
    withoutLeak(async () => {
      await connectTo("Sweden", "Gate");
      await waitForPlace("Sweden");
      assert.equal(await tab.visit(site("se")), "via carol-se");
      await connectTo("Germany", "Gate");
      await waitForPlace("Germany");
      assert.equal(await tab.visit(site("de")), "via carol-de");
      await connectTo("Sweden", "Gate");
      await waitForPlace("Sweden");
      assert.equal(await tab.visit(site("se-again")), "via carol-se");
      await connectTo("France", "Gate");
      const { details } = await waitFor("Blocked connection");
      assert.match(details, /Restart the browser/);
      assert.equal(await tab.visit(site("fr")), "net::ERR_PROXY_CONNECTION_FAILED");
    }));

  await check("a SOCKS5 login is refused with the reason", () =>
    withoutLeak(async () => {
      await connectTo("203.0.113.9:1080", "Country not set");
      await waitForPlace("203.0.113.9:1080");
      const { details, logo } = await waitFor("Blocked connection");
      assert.equal(details, "Regular browser traffic is blocked. A SOCKS5 login needs the desktop app.Private windows connect directly. Allow Ekorre in private windows in your browser's extension settings.");
      assert.equal(logo, MASKED);
      assert.match(await tab.visit(site("socks")), /ERR_PROXY/);
      await popup.shot("popup-blocked", 340, 540);
    }));

  await check("the service worker can stop and the login still works", () =>
    withoutLeak(async () => {
      await connectTo(`127.0.0.1:${gateway.port}`, "Country not set");
      await waitFor("Connected");
      await popup.close();
      await browser.stopServiceWorker();
      // Chromium drops the login that it remembers, and has to ask the extension again.
      refusesOnce = true;
      assert.equal(await tab.visit(site("worker")), "via alice");
      assert.equal(refusesOnce, false);
      popup = await browser.open(`chrome-extension://${EXTENSION_ID}/popup.html`);
      await popupReady(popup);
    }));

  await check("the toolbar popup shows all of every state in 340 by 540", () =>
    withoutLeak(async () => {
      const LONG = "South Georgia and the South Sandwich Islands";
      // A gateway of its own, because Chromium has room for only two logins at each.
      const text = `other.example.com:${gateway.port}:dave:s3cret\nsocks5://dave:s3cret@203.0.113.10:1080`;
      const add = { type: "add_proxies", text, scheme: "http", country: "GS" };
      await popup.run(`chrome.runtime.sendMessage(${JSON.stringify(add)})`);

      await connectTo("Sweden", "Gate");
      await waitForPlace("Sweden");
      const { details } = await waitFor("Connected", "Gate");
      assert.match(details, /^Only this browser uses the proxy\.Private windows connect directly/);
      assert.deepEqual(await onMap(), { ring: GREEN, country: "SE", head: MASKED });
      await popup.shot("popup-connected", 340, 540);
      await measurePopup("connected, with the notice about private windows");

      await connectTo(LONG, `other.example.com:${gateway.port}`);
      await waitForPlace(LONG);
      await waitFor("Connected");
      await measurePopup("connected, with the notice and the longest name");

      await connectTo(LONG, "203.0.113.10:1080");
      await waitFor("Blocked connection");
      assert.deepEqual(await onMap(), { ring: RED, country: "GS", head: MASKED });
      await popup.shot("popup-blocked-long", 340, 540);
      await measurePopup("blocked, with the longest name");

      await connectTo("Sweden", "Gate");
      await waitForPlace("Sweden");
    }));

  await check("Disconnect takes the mask off, and Connect goes back to the same country", async () => {
    // The focus goes to the button that takes the place of the pressed one.
    const focused = "document.activeElement.id";
    await popup.run("(() => { const b = document.getElementById('disconnect'); b.focus(); b.click(); })()");
    const { place, logo } = await waitFor("Disconnected");
    assert.deepEqual([place, logo], ["Sweden", UNMASKED]);
    assert.deepEqual(await onMap(), { ring: RED, country: "SE", head: UNMASKED });
    assert.equal(await popup.run(focused), "connect");
    await popup.shot("popup-disconnected", 340, 540);
    await measurePopup("disconnected");
    await withoutLeak(async () => {
      await popup.run("document.getElementById('connect').click()");
      await waitFor("Connected", "Gate");
      assert.equal(await popup.run(focused), "disconnect");
      assert.equal(await tab.visit(site("again")), "via carol-se");
    });
  });

  await check("the list of countries can be searched and left with the keyboard", async () => {
    await popup.run("document.getElementById('switch').click()");
    assert.equal(await popup.run("document.activeElement.id"), "search");
    await until("the flags in view load", () =>
      popup.run("document.querySelector('.entry .flag')?.naturalWidth > 0"),
    );
    await popup.shot("popup-countries", 340, 540);
    const press = (key: string): Promise<void> =>
      popup.run(`void document.activeElement.dispatchEvent(new KeyboardEvent("keydown", { key: "${key}", bubbles: true, cancelable: true }))`);
    const type = (text: string): Promise<Array<string>> =>
      popup.run(`(() => {
        const search = document.getElementById("search");
        search.value = ${JSON.stringify(text)};
        search.dispatchEvent(new Event("input"));
        return [...document.querySelectorAll(".entry .name")].map((name) => name.textContent);
      })()`);
    assert.deepEqual(await type("swe"), ["Sweden"]);
    assert.equal(await popup.run("document.querySelector('.entry').ariaCurrent"), "true");
    assert.deepEqual(await type("zz"), []);
    await press("Escape");
    assert.equal(await popup.run("document.getElementById('countries').hidden"), false);
    await type("");
    await press("Escape");
    assert.equal(await popup.run("document.activeElement.id"), "switch");
  });

  await desktop.start();
  // Chromium alone can use neither of these: one is a SOCKS5 proxy with a login.
  await desktop.ekorre(["import", "--country", "DE"], `socks5://anna:d3sktop@127.0.0.1:${exits.port}`);
  await desktop.ekorre(["import", "--country", "SE"], `http://sven:d3sktop@127.0.0.1:${exits.port}`);
  await desktop.ekorre(["settings", "--exit-check-url", "https://exit.test/"]);

  await check("the desktop app is found, and its connection is used for the same country", async () => {
    assert.match(await desktop.ekorre(["connect", "SE"]), /192\.0\.2\.24/);
    exits.served.length = 0;
    await popup.close();
    popup = await browser.open(`chrome-extension://${EXTENSION_ID}/popup.html`);
    await popupReady(popup);
    await connectTo("Sweden");
    const { logo } = await waitFor("Connected", "Using desktop connection");
    assert.equal(logo, MASKED);
    // Here the real tunnel would carry it.
    assert.equal(await tab.visit(site("desktop")), "direct");
    assert.deepEqual(exits.served, [], "the browser used a second proxy");
    await popup.shot("popup-desktop", 340, 540);
  });

  await check("a SOCKS5 proxy with a login works through a port of the desktop app", () =>
    withoutLeak(async () => {
      await connectTo("Germany");
      await waitFor("Connected", "Through the desktop app");
      assert.equal(await tab.visit(site("lease")), "via anna");
      assert(exits.served.includes("anna site.example"), "the proxy gets the name");
      assert.equal(await tab.visit("https://secure.example/"), "secure");
      await popup.shot("popup-leased", 340, 540);
    }));

  await check("each country gets a port of its own", () =>
    withoutLeak(async () => {
      await desktop.ekorre(["disconnect"]);
      await connectTo("Sweden");
      await waitForPlace("Sweden");
      await waitFor("Connected", "Through the desktop app");
      assert.equal(await tab.visit(site("se-lease")), "via sven");
      await connectTo("Germany");
      await waitForPlace("Germany");
      await waitFor("Connected", "Through the desktop app");
      assert.equal(await tab.visit(site("de-lease")), "via anna");
    }));

  await check("a disconnect of the desktop moves the browser to a port", () =>
    withoutLeak(async () => {
      await desktop.ekorre(["connect", "DE"]);
      await waitFor("Connected", "Using desktop connection");
      await desktop.ekorre(["disconnect"]);
      await waitFor("Connected", "Through the desktop app");
      assert.equal(await tab.visit(site("handover")), "via anna");
    }));

  await check("a port that the desktop app closed gives way to a new one", () =>
    withoutLeak(async () => {
      // Replacing the configuration, even with itself, closes every port.
      const backup = await desktop.ekorre(["config", "export", "--include-secrets"]);
      await desktop.ekorre(["config", "import", "-", "--yes"], backup);
      await until("a new port", async () => (await tab.visit(site("new-port"))) === "via anna");
      await waitFor("Connected", "Through the desktop app");
    }));

  await check("a dead daemon blocks the browser, and its return unblocks it", () =>
    withoutLeak(async () => {
      await desktop.kill();
      const { details, logo } = await waitFor("Blocked connection");
      assert.match(details, /desktop service is not running|desktop app stopped/);
      assert.equal(logo, MASKED);
      for (const path of ["lost-1", "lost-2"]) {
        assert.match(await tab.visit(site(path)), /^net::ERR_/);
      }
      await desktop.start();
      await waitFor("Connected", "Through the desktop app");
      assert.equal(await tab.visit(site("back")), "via anna");
    }));

  await check("a dead native host blocks the browser until it runs again", () =>
    withoutLeak(async () => {
      await host.killHost();
      await waitFor("Blocked connection");
      assert.match(await tab.visit(site("no-host")), /^net::ERR_/);
      await waitFor("Connected", "Through the desktop app");
      assert.equal(await tab.visit(site("new-host")), "via anna");
    }));

  await check("the native host gets no login of the user", async () => {
    const types = new Set((await host.requests()).map(({ type }) => type));
    assert.deepEqual(types, new Set(["close_lease", "hello", "list_countries", "open_lease"]));
    const bytes = await host.bytes();
    for (const secret of ["s3cret", "alice", "bob", "carol", "203.0.113.9"]) {
      assert(!bytes.includes(secret), `the extension sent ${secret}`);
    }
  });

  await check("a restart of the browser opens no direct request", () =>
    withoutLeak(async () => {
      await connectTo(`127.0.0.1:${gateway.port}`, "Country not set");
      await waitFor("Connected");
      await browser.quit();
      await keepInstalled();
      gateway.served.length = 0;
      browser = new Browser(site("cold-start"));
      await until("the first page loads through the proxy", () =>
        gateway.served.some((line) => line === `alice ${site("cold-start")}`)).catch(async () => {
        const targets = (await browser.targets()).map(({ type, url }) => `${type} ${url}`);
        throw new Error(JSON.stringify([gateway.served, website.directHits, targets]));
      });
      await openPages();
      // The restart also freed the gateway, so France works now.
      await connectTo("France", "Gate");
      await waitForPlace("France");
      assert.equal(await tab.visit(site("fr")), "via carol-fr");
    }));

  await check("a dead proxy is an error page, and Disconnect goes back to direct", async () => {
    await withoutLeak(async () => {
      gateway.stop();
      assert.match(await tab.visit(site("dead")), /^net::ERR_/);
    });
    await popup.run("document.getElementById('disconnect').click()");
    await waitFor("Disconnected");
    assert.equal(await tab.visit(site("end")), "direct");
  });
} catch (error) {
  console.error(await Bun.file(join(folder, "stderr.log")).text().then((log) => log.slice(-2000)));
  throw error;
} finally {
  await browser.quit();
  await desktop.kill();
  website.stop();
  await rm(folder, { recursive: true, force: true });
}
process.exit(0);
