import { readFile } from 'node:fs/promises';
import { join } from 'node:path';
import { ImageResponse } from 'takumi-js/response';
import { appName } from './shared';

// The dark theme of global.css as hex, because the renderer runs outside the page.
const colors = {
  background: '#221813',
  text: '#f6ece6',
  muted: '#cfbdb1',
  accent: '#eaaa86',
};

const root = process.cwd();

/** The image that link previews show: the squirrel, the title and the description. */
export async function renderOgImage({
  title,
  description,
}: {
  title: string;
  description?: string;
}) {
  const [font, logo] = await Promise.all([
    readFile(join(root, 'src/fonts/schibsted-grotesk.woff2')),
    readFile(join(root, 'public/brand/ekorre-head.svg'), 'base64'),
  ]);

  return new ImageResponse(
    <div
      style={{
        display: 'flex',
        flexDirection: 'column',
        width: '100%',
        height: '100%',
        padding: '72px 80px',
        color: colors.text,
        backgroundColor: colors.background,
        borderBottom: `16px solid ${colors.accent}`,
        fontFamily: 'Schibsted Grotesk',
      }}
    >
      <div style={{ display: 'flex', alignItems: 'center', gap: '20px' }}>
        <img src={`data:image/svg+xml;base64,${logo}`} alt="" width={92} height={92} />
        <span style={{ fontSize: '44px', fontWeight: 800, letterSpacing: '0.05em' }}>{appName}</span>
      </div>
      <div style={{ display: 'flex', flexDirection: 'column', marginTop: 'auto', gap: '20px' }}>
        <span
          style={{
            fontSize: '80px',
            fontWeight: 800,
            lineHeight: 1.05,
            letterSpacing: '-0.015em',
            color: colors.accent,
          }}
        >
          {title}
        </span>
        <span style={{ fontSize: '36px', lineHeight: 1.35, color: colors.muted }}>{description}</span>
      </div>
    </div>,
    {
      width: 1200,
      height: 630,
      format: 'webp',
      fonts: [{ name: 'Schibsted Grotesk', data: font }],
    },
  );
}
