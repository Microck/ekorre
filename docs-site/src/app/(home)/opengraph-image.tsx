import { renderOgImage } from '@/lib/og-image';
import { appName, siteDescription } from '@/lib/shared';

export const dynamic = 'force-static';
export const alt = appName;
export const size = { width: 1200, height: 630 };
export const contentType = 'image/webp';

export default function Image() {
  return renderOgImage({ title: 'Your proxies, any country', description: siteDescription });
}
