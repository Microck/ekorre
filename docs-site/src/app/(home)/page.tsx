import type { Metadata } from 'next';
import { createHighlights } from 'fumadocs-core/highlight/highlights';
import { createServerCodeBlock } from 'fumadocs-ui/components/codeblock.rsc';
import Image from 'next/image';
import Link from 'next/link';
import { codeThemes } from '@/lib/code-themes';
import { docsRoute, siteDescription } from '@/lib/shared';

/** All the words on this page. Edit them here and leave the markup below alone. */
const copy = {
  title: 'Route your whole computer through proxies you already own.',
  lead: 'Pick a country, route every app through a matching proxy, and block direct traffic automatically if the proxy drops.',
  primaryAction: 'Get started',
  secondaryAction: 'Read the docs',
  status: 'Verified live on Linux, macOS, and Windows. Download from GitHub Releases or build from source.',
};

// The commands of the README quickstart. Keep them runnable.
const example = `echo 'socks5://user:password@203.0.113.7:1080' | ekorre import --country SE
ekorre probe
ekorre connect SE`;

export const metadata: Metadata = { description: siteDescription };

const ServerCodeBlock = createServerCodeBlock({ highlighter: createHighlights({ themes: codeThemes }) });

const focusRing = 'focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-fd-ring';

export default function HomePage() {
  return (
    // A 560px column plus its 24px side padding
    <div className="mx-auto w-full max-w-[608px] px-6 py-20 md:py-28">
      {/*
        The outlines are black, so the dark theme needs a light edge around them. The negative margin cancels
        the empty space inside the SVG, which lines the squirrel up with the text.
      */}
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
        {copy.title}
      </h1>
      <p className="mt-3 text-base leading-relaxed text-fd-muted-foreground">{copy.lead}</p>
      <div className="mt-7 flex flex-wrap items-center gap-5">
        <Link
          href={`${docsRoute}/quickstart`}
          className={`rounded-md bg-fd-primary px-4 py-2 text-sm font-medium text-fd-primary-foreground hover:bg-fd-primary/90 ${focusRing}`}
        >
          {copy.primaryAction}
        </Link>
        <Link
          href={docsRoute}
          className={`inline-flex items-center gap-1 rounded-sm text-sm font-medium text-fd-foreground underline-offset-4 hover:text-fd-primary hover:underline ${focusRing}`}
        >
          {copy.secondaryAction}
          <svg
            aria-hidden="true"
            viewBox="0 0 16 16"
            className="size-3.5"
            fill="none"
            stroke="currentColor"
            strokeWidth="1.5"
            strokeLinecap="round"
            strokeLinejoin="round"
          >
            <path d="M3 8h10M9 4l4 4-4 4" />
          </svg>
        </Link>
      </div>
      <div className="mt-10">
        {/*
          At this size and tracking the longest command just fits the column. The copy button would cover its
          end, so it is left to the quickstart.
        */}
        <ServerCodeBlock
          lang="bash"
          code={example}
          codeblock={{
            allowCopy: false,
            viewportProps: { className: 'text-xs tracking-[-0.02em]', style: { '--padding-right': 'calc(var(--spacing) * 4)' } },
          }}
        />
      </div>
      <p className="mt-8 text-xs leading-relaxed tracking-[-0.01em] text-fd-muted-foreground">{copy.status}</p>
    </div>
  );
}
