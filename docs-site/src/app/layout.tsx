import type { Metadata, Viewport } from 'next';
import { RootProvider } from 'fumadocs-ui/provider/next';
import localFont from 'next/font/local';
import StaticSearch from '@/components/search';
import { appName, siteDescription, siteUrl } from '@/lib/shared';
import './global.css';

const schibstedGrotesk = localFont({
  src: '../fonts/schibsted-grotesk.woff2',
  weight: '400 900',
  variable: '--font-schibsted-grotesk',
});

const commitMono = localFont({
  src: '../fonts/commit-mono.woff2',
  weight: '400',
  variable: '--font-commit-mono',
});

export const metadata: Metadata = {
  metadataBase: new URL(siteUrl),
  title: { default: appName, template: `%s | ${appName}` },
  description: siteDescription,
  applicationName: appName,
  openGraph: { siteName: appName, type: 'website' },
  twitter: { card: 'summary_large_image' },
};

// --color-fd-background of each mode, as hex because browsers read this outside the page
export const viewport: Viewport = {
  themeColor: [
    { media: '(prefers-color-scheme: light)', color: '#fef8f0' },
    { media: '(prefers-color-scheme: dark)', color: '#221813' },
  ],
};

export default function Layout({ children }: LayoutProps<'/'>) {
  return (
    <html
      lang="en"
      className={`${schibstedGrotesk.variable} ${commitMono.variable}`}
      suppressHydrationWarning
    >
      <body className="flex min-h-screen flex-col font-sans">
        <RootProvider search={{ SearchDialog: StaticSearch }}>{children}</RootProvider>
      </body>
    </html>
  );
}
