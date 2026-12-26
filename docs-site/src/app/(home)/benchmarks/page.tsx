import { readFileSync } from 'node:fs';
import type { Metadata } from 'next';
import Image from 'next/image';
import { z } from 'zod';

export const metadata: Metadata = {
  title: 'Benchmarks',
  description: 'What the privacy lab breaks before each Ekorre release, and what the tunnel costs in speed.',
};

const paths = [
  ['direct', 'No proxy'],
  ['socks5', 'Proxy alone'],
  ['tunnel', 'With Ekorre'],
] as const;

const measurement = z.object({
  median_us: z.number().positive(),
  p95_us: z.number().positive(),
  echo_mbps: z.number().positive(),
}).refine((value) => value.p95_us >= value.median_us);

const networkReport = z.object({
  version: z.string().regex(/^\d+\.\d+\.\d+$/),
  privacy_passed: z.literal(true),
  direct: measurement,
  socks5: measurement,
  tunnel: measurement,
});

/** What the lab in crates/ekorred/examples/netns-lab.rs does, and what has to happen. Keep them in step. */
const attacks = [
  ['The proxy goes away', 'Everything is blocked'],
  ['The daemon is killed', 'Everything stays blocked'],
  ['The tunnel device is deleted', 'Blocked until it is back'],
  ['The firewall rules are deleted', 'Restored within 2 seconds'],
  ['An app dials around the tunnel', 'Refused'],
  ['An app asks the network’s own DNS', 'Refused'],
] as const;

const link = 'underline underline-offset-4 hover:text-fd-primary focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-fd-ring';

/** Two bars from zero. The proxy alone is the baseline, so only Ekorre gets the accent. */
function Comparison({ title, note, proxy, ekorre, unit }: {
  title: string;
  note: string;
  proxy: number;
  ekorre: number;
  unit: string;
}) {
  const longest = Math.max(proxy, ekorre);
  return (
    <section className="mt-10">
      <h3 className="text-base font-semibold">{title}</h3>
      <p className="mt-1 text-sm text-fd-muted-foreground">{note}</p>
      <dl className="mt-4 grid grid-cols-[6rem_1fr] items-center gap-y-2 text-sm">
        {([['Proxy alone', proxy, 'bg-fd-border'], ['With Ekorre', ekorre, 'bg-fd-primary']] as const).map(([name, value, color]) => (
          <div key={name} className="contents">
            <dt>{name}</dt>
            <dd className="flex items-center gap-2">
              {/* The value stands after the bar, so the longest one leaves room for it. */}
              <span
                aria-hidden="true"
                className={`h-5 shrink-0 rounded-r-sm ${color}`}
                style={{ width: `calc((100% - 6rem) * ${value / longest})` }}
              />
              <span className="font-medium whitespace-nowrap">{Math.round(value)} {unit}</span>
            </dd>
          </div>
        ))}
      </dl>
    </section>
  );
}

export default function BenchmarksPage() {
  const file = process.env.EKORRE_NETWORK_REPORT;
  const report = file ? networkReport.parse(JSON.parse(readFileSync(file, 'utf8'))) : null;
  return (
    // The same column as the home page.
    <article className="mx-auto w-full max-w-[608px] px-6 py-20 md:py-28">
      <Image
        src="/brand/ekorre.svg"
        alt=""
        width={48}
        height={48}
        unoptimized
        priority
        className="-ml-[3px] dark:drop-shadow-[0_0_0.5px_var(--color-fd-muted-foreground)]"
      />
      <h1 className="mt-6 text-2xl leading-tight font-semibold tracking-[-0.02em] text-balance sm:text-3xl">
        {report ? 'Zero packets got out around the tunnel.' : 'No release ships until it survives this lab.'}
      </h1>
      <p className="mt-3 text-base leading-relaxed text-fd-muted-foreground">
        {report
          ? `Before each release, a Linux lab tries to make Ekorre leak. One leaked packet stops the release. These are the results for ${report.version}.`
          : 'A Linux lab tries to make Ekorre leak. One leaked packet stops the release. The latest release has no published measurements yet.'}
      </p>

      <dl className="mt-10 divide-y divide-fd-border/35 border-y border-fd-border/35 text-sm">
        {attacks.map(([attack, outcome]) => (
          <div key={attack} className="flex flex-col justify-between gap-x-6 py-3 sm:flex-row">
            <dt>{attack}</dt>
            <dd className="text-fd-muted-foreground">{outcome}</dd>
          </div>
        ))}
      </dl>

      {report && (
        <>
          <h2 className="mt-16 text-xl font-semibold tracking-[-0.01em]">What it costs in speed</h2>
          <Comparison
            title="Time per round trip"
            note="Shorter is better. 1,000 µs is one millisecond."
            proxy={report.socks5.median_us}
            ekorre={report.tunnel.median_us}
            unit="µs"
          />
          <Comparison
            title="Throughput"
            note="Longer is better."
            proxy={report.socks5.echo_mbps}
            ekorre={report.tunnel.echo_mbps}
            unit="Mbit/s"
          />
          <p className="mt-8 text-sm leading-relaxed text-fd-muted-foreground">
            Both routes use the same proxy on one shared Linux machine, with no internet in between. Speeds vary from
            run to run.
          </p>

          <details className="mt-6 text-sm">
            <summary className="w-fit cursor-pointer font-medium hover:text-fd-primary focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-fd-ring">All measurements</summary>
            <table className="mt-4 w-full text-right">
              <thead className="text-fd-muted-foreground">
                <tr>
                  <th scope="col" className="py-2 text-left font-normal">Route</th>
                  <th scope="col" className="font-normal">Median</th>
                  <th scope="col" className="pl-3 font-normal">95th percentile</th>
                  <th scope="col" className="pl-3 font-normal">Mbit/s</th>
                </tr>
              </thead>
              <tbody className="divide-y divide-fd-border/35 border-t border-fd-border/35">
                {paths.map(([key, name]) => (
                  <tr key={key}>
                    <th scope="row" className="py-2.5 text-left font-normal">{name}</th>
                    <td>{report[key].median_us.toFixed(0)} µs</td>
                    <td>{report[key].p95_us.toFixed(0)} µs</td>
                    <td>{Math.round(report[key].echo_mbps).toLocaleString('en-US')}</td>
                  </tr>
                ))}
              </tbody>
            </table>
            <p className="mt-4 leading-relaxed text-fd-muted-foreground">
              Linux x86-64. 100 round trips on an open connection, then 4 MiB sent and echoed back.{' '}
              <a className={link} href={`https://github.com/Microck/ekorre/releases/download/v${report.version}/network-results.json`}>
                Download the JSON
              </a>
            </p>
          </details>
        </>
      )}

      <p className="mt-16 text-sm leading-relaxed text-fd-muted-foreground">
        The lab covers whole-device mode on Linux. It does not test Windows, macOS, separate windows or real proxy
        providers.{' '}
        <a className={link} href="https://github.com/Microck/ekorre/blob/main/crates/ekorred/examples/netns-lab.rs">
          Read the test
        </a>
      </p>
    </article>
  );
}
