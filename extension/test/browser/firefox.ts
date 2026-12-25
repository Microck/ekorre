/**
 * The built extension in a real Firefox, paired through the real `ekorre-nmh` with the real
 * `ekorred-dev`. `scripts/test-e2e.sh firefox` builds everything and runs this. `FIREFOX` names
 * another browser binary, and `EKORRE_PROGRAMS` another folder with debug builds.
 *
 * The routes are what differs from Chromium, so this sends the popup's commands without clicking, and
 * then looks at the popup once. `SHOTS` names a folder for screenshots of the pages.
 */

import { strict as assert } from "node:assert";
import { mkdir, mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import type { Command, Reply, View } from "../../src/messages.ts";
import type { Choice } from "../../src/route.ts";
import { Desktop, NATIVE_HOST, recordHost, startProxy, startWebsite, until } from "./servers.ts";

const UUID = "3b0f6f0e-7d0a-4c53-9a53-0d2a5f1c7b10";
const folder = await mkdtemp(join(tmpdir(), "ekorre-firefox-"));
const desktop = new Desktop(folder);
const website = await startWebsite();
const site = (path: string): string => `http://site.example:${website.port}/${path}`;

const install = Bun.spawnSync([NATIVE_HOST, "install", "--browser", "firefox"], {
  env: desktop.environment,
});
assert.equal(install.exitCode, 0, install.stdout.toString());
const host = await recordHost(
  join(folder, ".mozilla/native-messaging-hosts/dev.micr.ekorre.json"),
  folder,
);

await mkdir(join(folder, "profile"));
const preferences = {
  // Every name leads here, so a request without a proxy reaches the website and is seen.
  "network.dns.forceResolve": "127.0.0.1",
  "extensions.webextensions.uuids": JSON.stringify({ "ekorre@micr.dev": UUID }),
  "browser.shell.checkDefaultBrowser": false,
  "datareporting.policy.dataSubmissionEnabled": false,
  "app.update.enabled": false,
  "network.captive-portal-service.enabled": false,
  "network.connectivity-service.enabled": false,
  "dom.security.https_first": false,
};
await Bun.write(
  join(folder, "profile/user.js"),
  Object.entries(preferences)
    .map(([name, value]) => `user_pref(${JSON.stringify(name)}, ${JSON.stringify(value)});\n`)
    .join(""),
);

type Result = Record<string, any>;

const firefox = Bun.spawn(
  [
    process.env["FIREFOX"] ?? "firefox",
    "--headless",
    "--no-remote",
    "--profile",
    join(folder, "profile"),
    "--remote-debugging-port=0",
  ],
  {
    // The variable lets this script open a page of the extension.
    env: { ...desktop.environment, MOZ_REMOTE_ALLOW_SYSTEM_ACCESS: "1" },
    stdout: "ignore",
    stderr: Bun.file(join(folder, "stderr.log")),
  },
);
const log = (): Promise<string> => Bun.file(join(folder, "stderr.log")).text().catch(() => "");
const ADDRESS = /WebDriver BiDi listening on (ws:\S+)/;

let socket: WebSocket;
let lastId = 0;
const waiting = new Map<number, (message: Result) => void>();

async function send(method: string, params: Result = {}): Promise<Result> {
  lastId += 1;
  const id = lastId;
  const reply = new Promise<Result>((resolve) => waiting.set(id, resolve));
  socket.send(JSON.stringify({ id, method, params }));
  const message = await reply;
  if (message["type"] === "error") {
    throw new Error(`${method}: ${message["message"]}`);
  }
  return message["result"];
}

async function openTab(): Promise<string> {
  return (await send("browsingContext.create", { type: "tab" }))["context"];
}

async function run<T>(context: string, expression: string): Promise<T> {
  const { result, exceptionDetails } = await send("script.evaluate", {
    expression: `Promise.resolve(${expression}).then((value) => JSON.stringify(value ?? null))`,
    target: { context },
    awaitPromise: true,
  });
  assert(!exceptionDetails, JSON.stringify(exceptionDetails));
  return JSON.parse(result.value);
}

/** WebDriver may not go to an extension's page, so the browser window itself opens it. */
async function openExtensionPage(url: string): Promise<string> {
  const { contexts } = await send("browsingContext.getTree", { "moz:scope": "chrome" });
  const [window] = contexts as Array<Result>;
  await send("script.evaluate", {
    expression: `void gBrowser.addTrustedTab(${JSON.stringify(url)}, { inBackground: false })`,
    target: { context: window?.["context"] },
    awaitPromise: false,
  });
  let found = "";
  await until("the extension page opens", async () => {
    const tabs = (await send("browsingContext.getTree"))["contexts"] as Array<Result>;
    found = tabs.find((context) => context["url"] === url)?.["context"] ?? "";
    return found;
  });
  await until("it loads", () => run(found, "document.readyState === 'complete'"));
  return found;
}

let tab = "";
let page = "";

/** The text of a page, or the network error that it ended in. */
async function visit(url: string): Promise<string> {
  try {
    await send("browsingContext.navigate", { context: tab, url, wait: "complete" });
  } catch (error) {
    return `failed: ${(error as Error).message}`;
  }
  return run(tab, "document.body.innerText");
}

const command = (value: Command): Promise<Reply> =>
  run(page, `chrome.runtime.sendMessage(${JSON.stringify(value)})`);
/** What the popup would show now. */
const view = (): Promise<View> => run(page, "globalThis.lastView");

async function connectTo(choice: Choice, kind: View["situation"]["kind"]): Promise<void> {
  assert.equal((await command({ type: "turn_on", choice })).type, "done");
  await waitFor(kind, choice);
}

async function waitFor(kind: View["situation"]["kind"], choice?: Choice): Promise<void> {
  const isThere = async (): Promise<boolean> => {
    const { situation, choice: current } = await view();
    return situation.kind === kind && (!choice || JSON.stringify(current) === JSON.stringify(choice));
  };
  await until(kind, isThere).catch(async () => {
    throw new Error(`no ${kind}, but ${JSON.stringify((await view()).situation)}`);
  });
}

async function shot(name: string, context: string): Promise<void> {
  const shots = process.env["SHOTS"];
  if (!shots) {
    return;
  }
  await mkdir(shots, { recursive: true });
  const { data } = await send("browsingContext.captureScreenshot", { context, origin: "document" });
  await Bun.write(join(shots, `${name}.png`), Buffer.from(data, "base64"));
}

async function check(name: string, action: () => Promise<void>): Promise<void> {
  const start = performance.now();
  await action();
  console.log(`ok  ${name} (${Math.round(performance.now() - start)} ms)`);
}

async function withoutLeak(action: () => Promise<void>): Promise<void> {
  website.directHits.length = 0;
  await action();
  await Bun.sleep(100);
  assert.deepEqual(website.directHits, [], "a request went out without a proxy");
}

const gateway = await startProxy(
  (username, password) => Boolean(username) && password === "s3cret",
  website.tlsPort,
);
/** The proxy of the desktop app. The extension never learns its login. */
const exits = await startProxy((_, password) => password === "d3sktop", website.tlsPort);
const form = {
  endpoint: `gate.example.com:${gateway.port}`,
  username: "{username}-{country}",
  password: "{password}",
};

try {
  await until("Firefox listens", async () => ADDRESS.test(await log()), 20_000);
  socket = new WebSocket(`${ADDRESS.exec(await log())?.[1]}/session`);
  socket.addEventListener("message", ({ data }) => {
    const message = JSON.parse(String(data)) as Result;
    waiting.get(message["id"])?.(message);
  });
  await new Promise((resolve) => socket.addEventListener("open", resolve));
  await send("session.new", {
    capabilities: { alwaysMatch: { acceptInsecureCerts: true } },
  });
  const path = join(import.meta.dir, "../../dist/firefox");
  const { extension } = await send("webExtension.install", { extensionData: { type: "path", path } });
  assert.equal(extension, "ekorre@micr.dev");
  tab = await openTab();
  page = await openExtensionPage(`moz-extension://${UUID}/popup.html`);
  await run(
    page,
    `void chrome.runtime.connect({ name: "view" }).onMessage.addListener((v) => { globalThis.lastView = v; })`,
  );
  await until("the first state", view);

  await check("while off, requests go direct and the website sees them", async () => {
    assert.equal(await visit(site("off")), "direct");
    assert(website.directHits.includes("/off"));
  });

  const text = [
    `http://alice:s3cret@gate.example.com:${gateway.port}`,
    `socks5://bob:s3cret@gate.example.com:${gateway.port}`,
    `http://alice:wrong@gate.example.com:${gateway.port}`,
    "http://203.0.113.9:1",
  ].join("\n");
  assert.deepEqual(await command({ type: "add_proxies", text, scheme: "http", country: null }), {
    type: "added",
    count: 4,
  });
  const template = {
    id: "custom",
    name: "Gate",
    schemes: ["http", "socks5"] as const,
    rotating: form,
    sticky: null,
    documented_ports: [],
    docs_url: null,
  };
  const account = { template, username: "carol", password: "s3cret", port: null, session: "rotating" } as const;
  for (const scheme of ["http", "socks5"] as const) {
    await command({
      type: "add_account",
      account: { ...account, scheme, countries: ["DE", "FR", "SE"] },
    });
  }
  await until("everything is saved", async () => (await view()).sources.length === 6);
  const { sources } = await view();
  const [httpAccount, socksAccount, http, socks, wrong, dead] = sources.map(({ id }) => id);
  const own = (source: string | undefined, country: "DE" | "FR" | "SE" | null = null): Choice => ({
    via: "own",
    source: source ?? "",
    country,
  });

  await check("an HTTP proxy with a login carries pages and TLS", () =>
    withoutLeak(async () => {
      await connectTo(own(http), "connected");
      assert.equal(await visit(site("http")), "via alice");
      assert.equal(await visit("https://secure.example/"), "secure");
      assert(gateway.served.includes("alice secure.example:443"));
      // The login is for the proxy, and the website must not see it.
      const seen = website.tunnelled.flatMap((headers) => [...headers.keys()]);
      assert(seen.includes("host") && !seen.some((name) => name.startsWith("proxy-")), seen.join());
      const policy = "chrome.privacy.network.webRTCIPHandlingPolicy.get({}).then((d) => d.value)";
      assert.equal(await run(page, policy), "proxy_only");
    }));

  await check("a SOCKS5 proxy gets the login and the name of the website", () =>
    withoutLeak(async () => {
      await connectTo(own(socks), "connected");
      assert.equal(await visit(site("socks")), "via bob");
      assert(gateway.served.includes("bob site.example"));
    }));

  await check("three countries of one gateway use their own logins", () =>
    withoutLeak(async () => {
      for (const source of [httpAccount, socksAccount]) {
        for (const country of ["SE", "DE", "FR", "SE"] as const) {
          await connectTo(own(source, country), "connected");
          assert.equal(await visit(site(country)), `via carol-${country.toLowerCase()}`);
        }
      }
    }));

  await check("a wrong login is an error page and is reported", () =>
    withoutLeak(async () => {
      await connectTo(own(wrong), "connected");
      assert.doesNotMatch(await visit(site("wrong")), /via|direct/);
      await until("the rejection shows", async () => (await view()).isLoginRejected);
    }));

  await check("a dead proxy is an error page", () =>
    withoutLeak(async () => {
      await connectTo(own(dead), "connected");
      assert.match(await visit(site("dead")), /^failed/);
    }));

  await check("a country of the desktop app blocks until the app runs", () =>
    withoutLeak(async () => {
      await connectTo({ via: "desktop", country: "DE" }, "blocked");
      assert.match(await visit(site("blocked")), /^failed/);
      await desktop.start();
      const list = `socks5://anna:d3sktop@127.0.0.1:${exits.port}`;
      await desktop.ekorre(["import", "--country", "DE"], list);
      await desktop.ekorre(["settings", "--exit-check-url", "https://exit.test/"]);
      // The daemon ran before it had a proxy, so the first request for a port may have failed.
      await connectTo({ via: "desktop", country: "DE" }, "connected");
      assert.equal(await visit(site("lease")), "via anna");
      assert(exits.served.includes("anna site.example"), "the proxy gets the name");
    }));

  await check("the same country uses the desktop connection", async () => {
    await desktop.ekorre(["connect", "DE"]);
    await waitFor("desktop");
    exits.served.length = 0;
    assert.equal(await visit(site("desktop")), "direct");
    assert.deepEqual(exits.served, [], "the browser used a second proxy");
  });

  await check("a dead daemon blocks the browser, and its return unblocks it", () =>
    withoutLeak(async () => {
      await desktop.ekorre(["disconnect"]);
      await waitFor("connected");
      await desktop.kill();
      await waitFor("blocked");
      assert.match(await visit(site("lost")), /^failed/);
      await desktop.start();
      await waitFor("connected");
      assert.equal(await visit(site("back")), "via anna");
    }));

  await check("a dead native host blocks the browser until it runs again", () =>
    withoutLeak(async () => {
      await host.killHost();
      await waitFor("blocked");
      assert.match(await visit(site("no-host")), /^failed/);
      await waitFor("connected");
      assert.equal(await visit(site("new-host")), "via anna");
    }));

  await check("the native host gets no login of the user", async () => {
    const types = new Set((await host.requests()).map(({ type }) => type));
    assert.deepEqual(types, new Set(["close_lease", "hello", "list_countries", "open_lease"]));
    const bytes = await host.bytes();
    for (const secret of ["s3cret", "alice", "bob", "carol", "gate.example.com"]) {
      assert(!bytes.includes(secret), `the extension sent ${secret}`);
    }
  });

  await check("the popup fits, and shows the fonts, the map and the mask", async () => {
    await connectTo(own(httpAccount, "SE"), "connected");
    const look = `(() => {
      const canvas = document.getElementById("canvas");
      return {
        body: [document.body.offsetWidth, document.body.offsetHeight, document.body.scrollHeight],
        title: document.getElementById("title").textContent,
        country: canvas.querySelector(".map [data-on]")?.id ?? null,
        head: canvas.querySelector(".disc img").src.split("/").pop(),
        hasFont: document.fonts.check("700 26px 'Schibsted Grotesk'") &&
          [...document.fonts].some(({ status }) => status === "loaded"),
      };
    })()`;
    const expected = {
      body: [340, 540, 540],
      title: "Connected",
      country: "SE",
      head: "ekorre-on-small.svg",
      hasFont: true,
    };
    assert.deepEqual(await run(page, look), expected);
    await shot("firefox-connected", page);
    await connectTo({ via: "own", source: "removed", country: "SE" }, "blocked");
    assert.deepEqual(await run(page, look), { ...expected, title: "Blocked connection" });
    await shot("firefox-blocked", page);
    await shot("firefox-options", await openExtensionPage(`moz-extension://${UUID}/options.html`));
  });

  await check("Disconnect goes back to direct", async () => {
    await command({ type: "turn_off" });
    await waitFor("off");
    assert.equal(await visit(site("end")), "direct");
  });
} catch (error) {
  console.error((await log()).slice(-2000));
  throw error;
} finally {
  firefox.kill();
  await firefox.exited;
  await desktop.kill();
  website.stop();
  await rm(folder, { recursive: true, force: true });
}
process.exit(0);
