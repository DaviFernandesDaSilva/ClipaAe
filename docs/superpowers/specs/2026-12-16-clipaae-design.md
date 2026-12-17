# ClipaAe — design

Date: 2026-12-16. Status: approved by Davi (language approach picked in chat).

## Intent

Turn Davi's working copy of Encore (yancelic/Encore, GPL-3.0) into **ClipaAe**,
his own Brazilian-first fork: new name everywhere, a selectable accent colour,
and a full PT-BR interface with a language selector. The clip-saved
notification + selectable sounds built earlier the same day are already
verified on real Windows hardware and carry over unchanged.

## Goals

1. **Rebrand** — productName/identifier/binaries/installer/icon/tray/filenames
   say ClipaAe; existing user data (config, clip library) migrates
   automatically from `%APPDATA%\Encore`; README presents ClipaAe and credits
   Encore/yancelic under GPL-3.0; the upstream auto-updater is removed so
   ClipaAe can never update itself back into Encore.
2. **Accent colour** — a Settings option (presets + free colour picker) that
   recolours the UI accent (primary/hover/lit/focus derive from one hex).
3. **PT-BR** — a real i18n system: locale dictionaries, language selector in
   Settings, PT-BR default, English available. Covers UI, tray menu,
   notifications, and the NSIS installer language.
4. **Sound names** — replace generic labels (Sound 11/33) with character
   names: Clássico/Classic (44.mp3), Clique/Click, Sininhos/Chime,
   Sino/Bell (11.mp3), Grave/Deep (33.mp3).

## Non-goals

- Renaming internal crates (`encore-common`, `encore-clipstore`, …): invisible
  to users, high churn, blocks future upstream merges.
- macOS/Linux branding polish beyond keeping builds green (Windows-first).
- New capture features.

## Approaches considered

- **PT-BR hardcoded** vs **i18n with selector**: Davi picked the selector —
  more work now, professional result, third languages become one file.
- **Identifier change with migration** vs **keeping `com.encore.clipper`**:
  migration wins; a fork keeping the upstream identity would share the
  updater/config namespace with Encore.
- **Version**: restart at 0.1.0 (fork identity) instead of continuing 0.8.x.

## Order

Phase 1 rebrand (+ sound names), Phase 2 accent colour, Phase 3 i18n/PT-BR.
Each phase verified (Windows-target checks, common tests, UI build, Playwright
settings) and tested by Davi on his PC before the next begins.
