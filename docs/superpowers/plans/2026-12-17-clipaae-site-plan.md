# ClipaAe Landing Site Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Build the ClipaAe landing page in `site/` (static, Vercel-served) per the approved design.

**Architecture:** One static page (`index.html` + `styles.css` + `main.js`, no build step, no dependencies). Download buttons resolve the latest GitHub release asset at runtime via the public GitHub API with a releases-page fallback. All imagery is real app screenshots already in the repo/workspace; fonts are copied from the app's own assets.

**Tech Stack:** HTML5, CSS (custom properties, no framework), vanilla JS (fetch), Vercel static hosting with Root Directory `site`.

**Spec:** `docs/superpowers/specs/2026-12-17-clipaae-site-design.md`

## Global Constraints

- Identity: onyx `#0c120c` background family, accent `#c20114`, text `#ecebf3`; Manrope body, Barlow Condensed display.
- PT-BR copy only (v1). No analytics, no custom domain, no EN version.
- Download must always resolve to the latest release's `ClipaAe_*_x64-setup.exe`; fallback `https://github.com/DaviFernandesDaSilva/ClipaAe/releases/latest`.
- Numbers shown are own verifiable ones only: presets ~45/75/113 MB per 30 s at 1080p60, recorder ~7 MB RAM, installer size/version come from the API at runtime.
- No copied text/assets from rustdesk.com or rscode.app — structure inspiration only.
- Footer credits: WhatsApp feedback (public number from the app), GitHub link, "fork do Encore (GPL-3.0)", "feito por Davi Fernandes da Silva".

## Review Focus

- GitHub API rate-limited/offline: button must still work via fallback link and never show a broken state.
- Release asset name changes in a future version: resolver matches `*_x64-setup.exe` suffix, not the full v0.1.0 name.
- Mobile viewport: hero type, screenshot and nav must not overflow at 360 px.
- Images missing/renamed: every `<img>` has alt text and the layout must not collapse.
- OG/Twitter cards: absolute URLs must point at the production origin once known; use relative-safe defaults plus canonical `https://clipaae.vercel.app/`.

---

### Task 1: Assets

**Files:**
- Create: `site/assets/icon.png` (from `apps/ui/src-tauri/icons/icon.png` or workspace 1024 icon, downscaled to 256)
- Create: `site/assets/biblioteca.png` (copy of `docs/assets/biblioteca.png`)
- Create: `site/assets/config-clip.png`, `site/assets/qualidade.png`, `site/assets/notificacoes.png`, `site/assets/onboarding.png`, `site/assets/instalador.png`, `site/assets/clips-novos.png` (from workspace screenshots)
- Create: `site/assets/og.png` (social preview image)
- Create: `site/assets/fonts/Manrope-Regular.ttf`, `Manrope-SemiBold.ttf`, `Manrope-ExtraBold.ttf`, `BarlowCondensed-Medium.ttf`, `BarlowCondensed-SemiBold.ttf` (copies from `apps/ui/src/assets/fonts/`)

- [ ] Copy assets; downscale any image wider than 1600 px; record final dimensions/sizes.
- [ ] Verify each file exists and is a valid image/font (`file` command).

### Task 2: Page structure and copy

**Files:**
- Create: `site/index.html`

- [ ] Head: title, meta description, OG/Twitter tags, favicon (icon.png), font preloads, stylesheet.
- [ ] Fixed nav: icon + ClipaAe!, links Recursos/Como funciona/FAQ, GitHub link, Baixar button (`data-download`).
- [ ] Hero: headline, value line with bold numbers, download + GitHub buttons, version/size line (`#release-info`), hero screenshot (biblioteca.png).
- [ ] Numbers band: presets table (Economia/Equilibrada/Alta, Mbps + MB/30 s), RAM, "sem conta, sem nuvem".
- [ ] Feature sections alternating text/screenshot: aviso na tela; biblioteca e selo Novo; editor + Ctrl+V; áudio em faixas; qualidade configurável; PT-BR e cor personalizável.
- [ ] Como funciona: 3 numbered steps.
- [ ] FAQ (`<details>`): SmartScreen, requisitos, onde ficam os clips, atualizações, feedback/diagnóstico.
- [ ] Final CTA + footer (WhatsApp, GitHub, GPL/Encore credit, author).
- [ ] Verify: open the file, all sections render, anchors resolve, alt texts present.

### Task 3: Styling

**Files:**
- Create: `site/styles.css`

- [ ] Tokens from spec; layout max-width ~1120 px; responsive breakpoints at 900/640 px; nav collapses to icon + Baixar on small screens.
- [ ] Buttons: primary red, ghost secondary; focus-visible states; reduced-motion respect.
- [ ] Screenshot frames: subtle border/radius/shadow on onyx; alternating feature rows stack on mobile.
- [ ] Verify via screenshots (Task 5).

### Task 4: Download resolver

**Files:**
- Create: `site/main.js`

- [ ] On load, fetch `https://api.github.com/repos/DaviFernandesDaSilva/ClipaAe/releases/latest`; find asset ending `_x64-setup.exe`; set all `[data-download]` hrefs to its `browser_download_url`; fill `#release-info` with `tag_name` + size in MB.
- [ ] On any failure, leave hrefs at the releases/latest fallback and hide the version line.
- [ ] Verify: with network, button resolves to the v0.1.0 asset; with fetch blocked (devtools), fallback still downloads.

### Task 5: Verification

- [ ] Serve `site/` locally (`python3 -m http.server`), screenshot desktop 1440×900 and mobile 390×844 with Playwright; inspect for overflow, contrast, alignment.
- [ ] Click-through: nav anchors, FAQ toggles, download button target, WhatsApp/GitHub links.
- [ ] Fix issues found; re-screenshot.

### Task 6: Ship

- [ ] Commit `site/` + plan/spec updates; `git format-patch --binary` for Davi (`git am --3way` from Downloads).
- [ ] Davi: push, create Vercel project (Import repo, Root Directory `site`, framework Other), confirm `clipaae.vercel.app` serves the page and the download button resolves.
