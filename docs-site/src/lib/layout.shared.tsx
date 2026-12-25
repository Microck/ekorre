import type { BaseLayoutProps } from 'fumadocs-ui/layouts/shared';
import Image from 'next/image';
import { appName } from './shared';

export function baseOptions(): BaseLayoutProps {
  return {
    githubUrl: 'https://github.com/Microck/ekorre',
    nav: {
      title: (
        <>
          {/* The head carries its own light outline, so one file reads on both backgrounds. */}
          <Image src="/brand/ekorre-head.svg" alt="" width={26} height={26} unoptimized />
          <span className="text-base font-extrabold tracking-[0.05em]">{appName}</span>
        </>
      ),
    },
  };
}
