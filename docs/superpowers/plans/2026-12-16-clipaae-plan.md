# ClipaAe — implementation plan

Spec: `docs/superpowers/specs/2026-12-16-clipaae-design.md`. Branch: `clipaae`.

## Phase 1 — Rebrand + sound names

- [ ] Sound renames: `ClipSound::{Classic, Click, Chime, Bell, Deep, None}`
      with serde aliases (`default`→Classic, `button`→Click,
      `confirmation`→Chime, `tone11`→Bell, `tone33`→Deep); TS type + labels.
- [ ] `tauri.conf.json`: productName ClipaAe, identifier com.davi.clipaae,
      version 0.1.0, window title ClipaAe. Workspace version 0.1.0.
- [ ] Recorder package `encore-recorder` → `clipaae-recorder` (Cargo.toml,
      winres, build.rs); UI package `encore-ui` → `clipaae-ui`; update
      references (tauri.windows.conf resources, build-installer.mjs,
      prepare-native-recorder.py, game_picker, lifecycle test, tray launch
      names, README commands).
- [ ] `config_dir()` → `ClipaAe` + one-time migration copying
      `%APPDATA%\Encore` when the new dir is absent (old dir left intact).
- [ ] Default clips dir `Videos\ClipaAe`; clip filename prefix `ClipaAe_`.
- [ ] Tray menu/tooltip + UI strings Encore → ClipaAe; theme storage key
      `clipaae.theme` (read legacy `encore.theme` as fallback).
- [ ] Updater: remove upstream endpoints/artifacts so ClipaAe never updates
      into Encore (UI update UI degrades to "no updates" gracefully).
- [ ] New icon set (Davi picks from generated options) via `tauri icon`.
- [ ] README rewritten for ClipaAe (PT-BR, credits to Encore/yancelic,
      GPL-3.0); LICENSE unchanged.
- [ ] Verify: cargo check (windows, recorder+common, tests), common tests,
      UI build, Playwright settings; patch to Davi for real-PC test.

## Phase 2 — Accent colour

- [ ] Config `accent_color: String` (hex, default current red).
- [ ] Settings → Appearance: preset swatches + colour input; apply by
      setting `--primary` and deriving `--primary-hover`, `--primary-lit`,
      `--accent`, `--focus` (color-mix in CSS or computed in TS).
- [ ] Verify + Davi test.

## Phase 3 — i18n / PT-BR

- [ ] `language` config (pt-BR default, en available); locale dictionaries
      `src/locales/{pt-BR,en}.ts` + `t()` helper; extract all UI strings.
- [ ] Recorder strings (tray, notifications) localized from config language.
- [ ] NSIS installer language pt-BR; dates/numbers pt-BR where displayed.
- [ ] Verify + Davi test.
