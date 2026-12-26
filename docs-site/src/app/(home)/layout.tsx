import { HomeLayout } from 'fumadocs-ui/layouts/home';
import { SiteFooter } from '@/components/site-footer';
import { baseOptions } from '@/lib/layout.shared';
import { docsRoute } from '@/lib/shared';

export default function Layout({ children }: LayoutProps<'/'>) {
  return (
    <HomeLayout
      {...baseOptions()}
      links={[
        { text: 'Documentation', url: docsRoute },
        { text: 'Quickstart', url: `${docsRoute}/quickstart` },
        { text: 'Command line', url: `${docsRoute}/reference/cli` },
        { text: 'Benchmarks', url: '/benchmarks' },
      ]}
    >
      {children}
      <SiteFooter />
    </HomeLayout>
  );
}
