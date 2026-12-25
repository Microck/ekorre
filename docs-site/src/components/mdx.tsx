import { Accordion, Accordions } from 'fumadocs-ui/components/accordion';
import { File, Files, Folder } from 'fumadocs-ui/components/files';
import { Step, Steps } from 'fumadocs-ui/components/steps';
import { Tab, Tabs } from 'fumadocs-ui/components/tabs';
import type { TabProps } from 'fumadocs-ui/components/tabs';
import defaultMdxComponents from 'fumadocs-ui/mdx';
import type { MDXComponents } from 'mdx/types';
import { Mermaid } from './mermaid';

/**
 * Keeps hidden tabs in the page. A link to a heading in a hidden tab, such as one in the table of
 * contents, opens that tab only when the heading exists.
 */
function MountedTab(props: TabProps) {
  return <Tab keepMounted {...props} />;
}

/** Every component that a page can use without an import. The defaults include Callout, Cards and Card. */
export function getMDXComponents(components?: MDXComponents) {
  return {
    ...defaultMdxComponents,
    Accordion,
    Accordions,
    File,
    Files,
    Folder,
    Mermaid,
    Step,
    Steps,
    Tab: MountedTab,
    Tabs,
    ...components,
  } satisfies MDXComponents;
}

export const useMDXComponents = getMDXComponents;

declare global {
  type MDXProvidedComponents = ReturnType<typeof getMDXComponents>;
}
