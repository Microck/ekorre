import { createGetUrl } from 'fumadocs-core/source';

export const appName = 'Ekorre';
export const siteDescription =
  'Switch your whole machine to any country through proxies you already own, with a fail-closed kill switch.';
export const docsRoute = '/docs';
export const docsImageRoute = '/og/docs';

/** The public address, which link previews need. */
export const siteUrl = process.env.NEXT_PUBLIC_SITE_URL ?? 'https://ekorre.micr.dev';

const getImageUrl = createGetUrl(docsImageRoute);

export function getPageImageUrl(page: { slugs: Array<string>; locale?: string }) {
  const segments = [...page.slugs, 'image.webp'];

  return { segments, url: getImageUrl(segments, page.locale) };
}
