import { remarkMdxMermaid } from 'fumadocs-core/mdx-plugins';
import { defineConfig } from 'fumadocs-mdx/config';
import { codeThemes } from './src/lib/code-themes';

export default defineConfig({
  mdxOptions: {
    // turns ```mermaid blocks into <Mermaid chart="..." />
    remarkPlugins: [remarkMdxMermaid],
    rehypeCodeOptions: { themes: codeThemes },
  },
});
