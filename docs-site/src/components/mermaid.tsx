import { useId } from 'react';
import { CodeBlock, Pre } from 'fumadocs-ui/components/codeblock';
import { render } from 'pele';
import type { RenderResult } from 'pele';

/** Lays the chart out for wide screens and for phones. `narrow` is absent when one layout fits both. */
function draw(chart: string, id: string): { wide: RenderResult; narrow?: RenderResult } | undefined {
  try {
    const wide = render(chart, { idPrefix: id });
    const narrow = render(chart, { idPrefix: `${id}narrow`, maxWidth: 320 });
    return { wide, narrow: narrow.width < wide.width ? narrow : undefined };
  } catch {
    return undefined;
  }
}

/**
 * Pele shrinks an SVG to its container, which takes the 14px labels of a wide chart down to 7px on
 * phones. The minimum width keeps them at 12px or more, and the chart scrolls sideways instead.
 */
function Drawing({ svg, width, className = '' }: { svg: string; width: number; className?: string }) {
  return (
    <div className={`overflow-x-auto ${className}`}>
      <div style={{ minWidth: Math.ceil(width * 0.86) }} dangerouslySetInnerHTML={{ __html: svg }} />
    </div>
  );
}

/**
 * Draws a Mermaid chart as SVG on the server, so pages load no diagram script. A chart that Pele
 * cannot read shows its source instead. Colors come from `.pele` in global.css.
 */
export function Mermaid({ chart }: { chart: string }) {
  const drawing = draw(chart, useId());

  if (!drawing) {
    return (
      <CodeBlock title="Mermaid">
        <Pre>{chart}</Pre>
      </CodeBlock>
    );
  }

  return (
    <div className="@container my-6">
      <Drawing
        svg={drawing.wide.svg}
        width={drawing.wide.width}
        className={drawing.narrow && '@max-[600px]:hidden'}
      />
      {drawing.narrow && (
        <Drawing
          svg={drawing.narrow.svg}
          width={drawing.narrow.width}
          className="@min-[600px]:hidden"
        />
      )}
    </div>
  );
}
