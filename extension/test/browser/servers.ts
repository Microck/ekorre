/** Real servers on this computer: a website, proxies that log, and the desktop app itself. */

import { strict as assert } from "node:assert";
import { chmod } from "node:fs/promises";
import { connect, createServer } from "node:net";
import type { AddressInfo, Socket } from "node:net";
import { join } from "node:path";

const ROOT = join(import.meta.dir, "../../..");
/** The folder with debug builds of the programs. Release builds ignore `EKORRE_SOCKET`. */
const PROGRAMS = process.env["EKORRE_PROGRAMS"] ?? join(ROOT, "target/debug");
export const NATIVE_HOST = join(PROGRAMS, "ekorre-nmh");
/** The certificate for `exit.test`, its authority, and a country database. */
const FIXTURES = join(ROOT, "crates/ekorre-net/tests/support");

/** The proxies answer plain requests by themselves, so one that arrives here came without them. */
export interface Website {
  readonly port: number;
  readonly directHits: Array<string>;
  /** Only tunnels lead here. */
  readonly tlsPort: number;
  /** The headers of each request that came through a tunnel. */
  readonly tunnelled: Array<Headers>;
  stop(): void;
}

export async function startWebsite(): Promise<Website> {
  const directHits: Array<string> = [];
  const tunnelled: Array<Headers> = [];
  const noStore = { headers: { "Cache-Control": "no-store", "Content-Type": "text/html" } };
  const plain = Bun.serve({
    port: 0,
    hostname: "127.0.0.1",
    fetch: (request) => {
      directHits.push(new URL(request.url).pathname);
      // The empty icon keeps the browser from asking for one later, when a proxy may be in use.
      return new Response('<link rel="icon" href="data:,">direct', noStore);
    },
  });
  const tls = Bun.serve({
    port: 0,
    hostname: "127.0.0.1",
    // The daemon verifies it for its exit check. The browsers here take any certificate.
    tls: {
      key: Bun.file(join(FIXTURES, "test-server-key.txt")),
      cert: Bun.file(join(FIXTURES, "test-server.crt")),
    },
    fetch: ({ headers }) => {
      tunnelled.push(headers);
      const isExitCheck = headers.get("host") === "exit.test";
      return new Response(isExitCheck ? "ip=192.0.2.24\n" : "secure", noStore);
    },
  });
  return {
    port: plain.port ?? 0,
    directHits,
    tlsPort: tls.port ?? 0,
    tunnelled,
    stop: () => {
      void plain.stop(true);
      void tls.stop(true);
    },
  };
}

export interface LoggingProxy {
  readonly port: number;
  /** `username target` of each request that got through, or `- target` for one without a login. */
  readonly served: Array<string>;
  stop(): void;
}

/**
 * An HTTP and SOCKS5 proxy that asks for a login if `accepts` turns down the one it got. Port 443 of
 * every host is the TLS website, and any other port shows a page that names the login.
 */
export async function startProxy(
  accepts: (username: string | null, password: string) => boolean,
  tlsPort: number,
): Promise<LoggingProxy> {
  const served: Array<string> = [];
  const sockets = new Set<Socket>();
  const server = createServer((socket) => {
    sockets.add(socket);
    socket.on("error", () => {});
    socket.on("close", () => sockets.delete(socket));
    socket.once("data", (first: Buffer) => {
      if (first[0] === 5) {
        socks5(socket, first, { accepts, served, tlsPort });
      } else {
        http(socket, first, { accepts, served, tlsPort });
      }
    });
  });
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const stop = (): void => {
    server.close();
    for (const socket of sockets) {
      socket.destroy();
    }
  };
  return { port: (server.address() as AddressInfo).port, served, stop };
}

interface Log {
  readonly accepts: (username: string | null, password: string) => boolean;
  readonly served: Array<string>;
  readonly tlsPort: number;
}

function page(username: string | null): string {
  const body = `via ${username ?? "-"}`;
  return `HTTP/1.1 200 OK\r\nCache-Control: no-store\r\nContent-Type: text/html\r\nContent-Length: ${body.length}\r\n\r\n${body}`;
}

/** The far end of a tunnel to `port` of any host. */
function openTunnel(socket: Socket, port: number, username: string | null, tlsPort: number): void {
  if (port === 443) {
    const website = connect(tlsPort, "127.0.0.1");
    website.on("error", () => socket.destroy());
    socket.on("close", () => website.destroy());
    socket.pipe(website).pipe(socket);
    return;
  }
  let buffered = "";
  socket.on("data", (chunk: Buffer) => {
    const heads = (buffered + chunk.toString("latin1")).split("\r\n\r\n");
    buffered = heads.pop() ?? "";
    for (const _ of heads) {
      socket.write(page(username));
    }
  });
}

function http(socket: Socket, first: Buffer, { accepts, served, tlsPort }: Log): void {
  let buffered = "";
  const read = (chunk: Buffer): void => {
    buffered += chunk.toString("latin1");
    for (let end = buffered.indexOf("\r\n\r\n"); end !== -1; end = buffered.indexOf("\r\n\r\n")) {
      const head = buffered.slice(0, end);
      buffered = buffered.slice(end + 4);
      const [method = "", target = ""] = head.split(" ");
      const encoded = /^proxy-authorization: basic (\S+)$/im.exec(head)?.[1];
      const [username = null, password = ""] = encoded ? atob(encoded).split(":") : [];
      if (!accepts(username, password)) {
        socket.write(
          'HTTP/1.1 407 Login\r\nProxy-Authenticate: Basic realm="gate"\r\nContent-Length: 0\r\n\r\n',
        );
        continue;
      }
      served.push(`${username ?? "-"} ${target}`);
      if (method === "CONNECT") {
        socket.off("data", read);
        socket.write("HTTP/1.1 200 OK\r\n\r\n");
        openTunnel(socket, Number(target.split(":").pop()), username, tlsPort);
        return;
      }
      socket.write(page(username));
    }
  };
  socket.on("data", read);
  read(first);
}

/** RFC 1928 with the login of RFC 1929, for tunnels only. */
function socks5(socket: Socket, first: Buffer, { accepts, served, tlsPort }: Log): void {
  const next = (): Promise<Buffer> => new Promise((resolve) => socket.once("data", resolve));
  const run = async (): Promise<void> => {
    let username: string | null = null;
    let password = "";
    if (first.subarray(2).includes(2)) {
      socket.write(Buffer.from([5, 2]));
      const login = await next();
      const length = login[1] ?? 0;
      username = login.subarray(2, 2 + length).toString();
      password = login.subarray(3 + length).toString();
      const isAccepted = accepts(username, password);
      socket.write(Buffer.from([1, isAccepted ? 0 : 1]));
      if (!isAccepted) {
        return;
      }
    } else if (accepts(null, "")) {
      socket.write(Buffer.from([5, 0]));
    } else {
      socket.end(Buffer.from([5, 0xff]));
      return;
    }
    const request = await next();
    if (request[1] !== 1) {
      // No datagrams, as with most providers.
      socket.end(Buffer.from([5, 7, 0, 1, 0, 0, 0, 0, 0, 0]));
      return;
    }
    // Type 3 is a name. An address here means that the browser looked the name up itself.
    const isName = request[3] === 3;
    const length = request[4] ?? 0;
    const target = isName ? request.subarray(5, 5 + length).toString() : "an address";
    served.push(`${username ?? "-"} ${target}`);
    socket.write(Buffer.from([5, 0, 0, 1, 127, 0, 0, 1, 0, 0]));
    openTunnel(socket, request.readUInt16BE(request.length - 2), username, tlsPort);
  };
  void run();
}

/**
 * The compiled `ekorred-dev`, driven with the compiled `ekorre`. It is the whole daemon without a
 * firewall and a tunnel, so a connected device really goes direct here.
 */
export class Desktop {
  /** For every program that must find this daemon, and nothing of the person who runs the test. */
  readonly environment: Record<string, string | undefined>;
  #daemon: Bun.Subprocess | null = null;

  constructor(private readonly folder: string) {
    this.environment = {
      ...process.env,
      EKORRE_SOCKET: join(folder, "ekorred.sock"),
      HOME: folder,
      XDG_CONFIG_HOME: "",
      SSL_CERT_FILE: undefined,
    };
  }

  async start(): Promise<void> {
    this.#daemon = Bun.spawn(
      [join(PROGRAMS, "examples/ekorred-dev"), this.folder, join(FIXTURES, "test-countries.mmdb")],
      {
        env: { ...this.environment, SSL_CERT_FILE: join(FIXTURES, "test-ca.crt") },
        stdout: "ignore",
      },
    );
    await until("the daemon answers", async () => (await this.#run(["status"], "")).code === 0);
  }

  /** Ends as a crash does: every client and every lease is gone at once. */
  async kill(): Promise<void> {
    this.#daemon?.kill("SIGKILL");
    await this.#daemon?.exited;
    this.#daemon = null;
  }

  /** Runs `ekorre` and gives what it printed. */
  async ekorre(command: Array<string>, stdin = ""): Promise<string> {
    const { code, out, err } = await this.#run(command, stdin);
    assert.equal(code, 0, `ekorre ${command.join(" ")}: ${out}${err}`);
    return out;
  }

  /** Never `spawnSync`: the proxies of the daemon run in this process and have to answer. */
  async #run(
    command: Array<string>,
    stdin: string,
  ): Promise<{ readonly code: number; readonly out: string; readonly err: string }> {
    const ekorre = Bun.spawn([join(PROGRAMS, "ekorre"), ...command], {
      env: this.environment,
      stdin: Buffer.from(stdin),
      stdout: "pipe",
      stderr: "pipe",
    });
    const [code, out, err] = await Promise.all([
      ekorre.exited,
      new Response(ekorre.stdout).text(),
      new Response(ekorre.stderr).text(),
    ]);
    return { code, out, err };
  }
}

type Json = Record<string, unknown>;

/** Everything that a browser wrote to the native host, and the process of the host. */
export interface Recording {
  /** The raw bytes, for a search. */
  bytes(): Promise<Buffer>;
  requests(): Promise<Array<Json>>;
  /** Ends the host that the browser started last. */
  killHost(): Promise<void>;
}

/** Puts a copy of stdin into a file on its way to the host that `manifest` names. */
export async function recordHost(manifest: string, folder: string): Promise<Recording> {
  const installed = (await Bun.file(manifest).json()) as Json;
  assert.equal(installed["path"], NATIVE_HOST);
  const [log, pid, script] = ["host.log", "host.pid", "host.sh"].map((name) =>
    join(folder, name),
  ) as [string, string, string];
  // `exec` keeps the process ID, and the host sees the arguments and pipes of the browser.
  await Bun.write(
    script,
    `#!/usr/bin/env bash\necho $$ >'${pid}'\nexec '${NATIVE_HOST}' "$@" < <(tee -a '${log}')\n`,
  );
  await chmod(script, 0o700);
  await Bun.write(manifest, JSON.stringify({ ...installed, path: script }));
  const bytes = async (): Promise<Buffer> => Buffer.from(await Bun.file(log).arrayBuffer());
  return {
    bytes,
    requests: async () => {
      const all = await bytes();
      const requests: Array<Json> = [];
      for (let at = 0; at < all.length; ) {
        const end = at + 4 + all.readUInt32LE(at);
        requests.push(JSON.parse(all.subarray(at + 4, end).toString())["request"]);
        at = end;
      }
      return requests;
    },
    killHost: async () => void process.kill(Number(await Bun.file(pid).text()), "SIGKILL"),
  };
}

export async function until(what: string, check: () => unknown, milliseconds = 5000): Promise<void> {
  const end = Date.now() + milliseconds;
  while (!(await check())) {
    if (Date.now() > end) {
      throw new Error(`timed out: ${what}`);
    }
    await Bun.sleep(25);
  }
}
