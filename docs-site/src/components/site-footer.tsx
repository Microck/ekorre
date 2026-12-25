const link = 'font-medium text-fd-foreground underline underline-offset-4 hover:text-fd-primary';

/** The credits that the database and font licenses ask for. Both license texts are in public/licenses. */
export function SiteFooter() {
  return (
    <footer className="mt-auto border-t">
      <div className="mx-auto flex w-full max-w-(--fd-layout-width) flex-col gap-2 px-6 py-8 text-sm text-fd-muted-foreground">
        <p>
          <a className={link} href="https://db-ip.com">
            IP Geolocation by DB-IP
          </a>
          , licensed under{' '}
          <a className={link} href="https://creativecommons.org/licenses/by/4.0/">
            CC BY 4.0
          </a>
          .
        </p>
        <p>
          Set in{' '}
          <a className={link} href="/licenses/schibsted-grotesk-OFL.txt">
            Schibsted Grotesk
          </a>{' '}
          and{' '}
          <a className={link} href="/licenses/commit-mono-OFL.txt">
            Commit Mono
          </a>
          , both under the SIL Open Font License 1.1.
        </p>
        <p>Copyright (C) 2026 Microck. Ekorre is licensed under AGPL-3.0-only.</p>
      </div>
    </footer>
  );
}
