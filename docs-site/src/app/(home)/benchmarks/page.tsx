import { readFileSync } from 'node:fs';
import type { Metadata } from 'next';
import { z } from 'zod';

export const metadata: Metadata = {
  title: 'Network benchmarks',
  description: 'Linux tunnel privacy checks and measurements from the latest Ekorre release.',
};

const paths = [
  ['direct', 'Direct'],
  ['socks5', 'SOCKS5'],
  ['tunnel', 'Ekorre via SOCKS5'],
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

export default function BenchmarksPage() {
  const file = process.env.EKORRE_NETWORK_REPORT;
  const report = file ? networkReport.parse(JSON.parse(readFileSync(file, 'utf8'))) : null;
  return (
    <article className="mx-auto w-full max-w-2xl space-y-6 px-6 py-16 leading-relaxed">
      <h1 className="text-3xl font-semibold">Network benchmarks</h1>
      {report ? (
        <>
          <p>Linux x86-64 · Ekorre {report.version} passed the whole-device privacy checks.</p>
          <div className="overflow-x-auto">
            <table className="w-full text-right text-sm tabular-nums">
              <caption className="pb-3 text-left">Local TCP round trips and echo throughput</caption>
              <thead>
                <tr className="border-b">
                  <th scope="col" className="py-2 text-left">Route</th>
                  <th scope="col">Median (µs)</th>
                  <th scope="col">P95 (µs)</th>
                  <th scope="col">Mbit/s</th>
                </tr>
              </thead>
              <tbody>
                {paths.map(([key, name]) => (
                  <tr key={key} className="border-b">
                    <th scope="row" className="py-3 text-left font-medium">{name}</th>
                    <td>{report[key].median_us.toFixed(1)}</td>
                    <td>{report[key].p95_us.toFixed(1)}</td>
                    <td>{report[key].echo_mbps.toFixed(1)}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
          <a className="underline underline-offset-4" href={`https://github.com/Microck/ekorre/releases/download/v${report.version}/network-results.json`}>Download measurements (JSON)</a>
        </>
      ) : (
        <p>The latest release has no published measurements yet.</p>
      )}
      <h2 className="text-xl font-semibold">What blocks a release</h2>
      <p>
        The Linux lab checks DNS, IPv4, IPv6 and UDP routing. It stops the proxy, kills the daemon,
        removes firewall rules and deletes the tunnel device. A failed check or missing report stops publication.
      </p>
      <h2 className="text-xl font-semibold">How to read the numbers</h2>
      <p>
        Each route reaches the same server on one Linux runner. After a warm-up, the lab times 100
        round trips on an open connection. P95 is the time by which 95 of them finished.
        It then streams 4 MiB and verifies the echo, counting the payload once.
      </p>
      <p>
        Compare Ekorre with SOCKS5 to see the cost of the tunnel. Runner load affects timings.
        These tests do not measure internet speeds, commercial providers, browser isolation or other operating systems.
      </p>
    </article>
  );
}
