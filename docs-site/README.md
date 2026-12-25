# Ekorre documentation site

[Fumadocs](https://fumadocs.dev) on Next.js, exported statically to `out/` and deployed to GitHub Pages (`https://ekorre.micr.dev`). The pages live in `content/docs/`.

```sh
pnpm install
pnpm dev
```

| Command | Purpose |
| --- | --- |
| `pnpm build` | Build the static export into `out/` (including `/search.json`, `/llms.txt`, `/llms-full.txt`, and static OG images) |
| `pnpm types:check`, `pnpm lint` | Check types and code style |
| `pnpm check:contrast` | Check every color pair of both modes against WCAG 2.2 AA |

## Brand

| File | Source in the repository |
| --- | --- |
| `public/brand/ekorre.svg` | `assets/icons/ekorre-on.svg` |
| `public/brand/ekorre-head.svg`, `src/app/icon.svg` | `assets/icons/ekorre-on-small.svg` |
| `src/fonts/` | `assets/fonts/`, with both OFL licenses |
| Colors in `src/app/global.css` | `assets/theme.json` for dark mode; light mode tokens are defined here |
