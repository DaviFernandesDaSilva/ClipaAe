import { test, expect, type Page } from '@playwright/test';
import { mockDesktop } from './fixtures';
import { whatsNewDecision, compareVersions, CHANGELOGS, type ChangelogEntry } from '../src/changelogs';
import { readFileSync } from 'node:fs';

const APP_VERSION = JSON.parse(readFileSync(new URL('../package.json', import.meta.url), 'utf8')).version as string;

const calls = (page: Page, command: string) => page.evaluate(
  (name) => window.__uiCalls.filter((call) => call.command === name), command,
);

const ENTRY: ChangelogEntry = { items: [{ icon: 'Sparkles', pt: 'Novidade', en: 'New thing' }] };
const LOGS = { '0.2.0': ENTRY };

test.describe('whatsNewDecision', () => {
  test('fresh install records silently, without showing', () => {
    expect(whatsNewDecision('0.2.0', '', false, LOGS)).toEqual({ show: false, markSeen: true });
  });

  test('pre-feature config (onboarding done, nothing recorded) counts as an update', () => {
    expect(whatsNewDecision('0.2.0', '', true, LOGS)).toEqual({ show: true, markSeen: false, entry: ENTRY });
  });

  test('same version shows nothing and records nothing', () => {
    expect(whatsNewDecision('0.2.0', '0.2.0', true, LOGS)).toEqual({ show: false, markSeen: false });
  });

  test('newer version with a changelog shows it', () => {
    expect(whatsNewDecision('0.2.0', '0.1.9', true, LOGS)).toEqual({ show: true, markSeen: false, entry: ENTRY });
  });

  test('newer version without a changelog records silently', () => {
    expect(whatsNewDecision('0.2.1', '0.2.0', true, LOGS)).toEqual({ show: false, markSeen: true });
  });

  test('patch release without its own entry still shows the feature release notes', () => {
    expect(whatsNewDecision('0.2.1', '0.1.11', true, LOGS)).toEqual({ show: true, markSeen: false, entry: ENTRY });
  });

  test('the shipped version has a changelog entry in both languages', () => {
    const entry = CHANGELOGS[APP_VERSION];
    expect(entry, `CHANGELOGS is missing an entry for the shipped version ${APP_VERSION}`).toBeTruthy();
    for (const item of entry.items) {
      expect(item.pt.trim().length).toBeGreaterThan(0);
      expect(item.en.trim().length).toBeGreaterThan(0);
    }
  });

  test('downgrade shows nothing', () => {
    expect(whatsNewDecision('0.1.9', '0.2.0', true, LOGS)).toEqual({ show: false, markSeen: false });
  });

  test('0.1.7 announces the anonymous usage statistics in both languages', () => {
    const entry = CHANGELOGS['0.1.7'];
    expect(entry).toBeTruthy();
    const item = entry.items.find((i) => i.icon === 'ChartColumn');
    expect(item).toBeTruthy();
    expect(item!.pt).toContain('estatísticas anônimas de uso');
    expect(item!.pt).toContain('Nenhum dado pessoal');
    expect(item!.pt).toContain('desligar nas Configurações');
    expect(item!.en).toContain('anonymous usage statistics');
    expect(item!.en).toContain('No personal data');
    expect(item!.en).toContain('turn it off in Settings');
    expect(item!.pt).not.toContain('—');
    expect(item!.en).not.toContain('—');
  });

  test('version compare is numeric, not lexicographic', () => {
    expect(compareVersions('0.10.0', '0.9.0')).toBeGreaterThan(0);
    expect(compareVersions('1.0', '1.0.0')).toBe(0);
  });
});

test('undetected game banner adds the game through the config and disappears', async ({ page }) => {
  const errors = await mockDesktop(page, { undetectedGame: 'Hollow Knight Silksong.exe' });
  await expect(page.getByText('Game not detected: Hollow Knight: Silksong is not in your games list.')).toBeVisible();
  await page.getByRole('button', { name: 'Add to games', exact: true }).click();
  await expect.poll(async () => (await calls(page, 'save_config')).length).toBeGreaterThan(0);
  expect((await calls(page, 'save_config')).at(-1)!.args.cfg.games).toContain('Hollow Knight Silksong.exe');
  await expect(page.getByText('Game not detected: Hollow Knight: Silksong is not in your games list.')).toHaveCount(0);
  expect(errors).toEqual([]);
});

test('undetected game banner ignore persists through the config', async ({ page }) => {
  await mockDesktop(page, { undetectedGame: 'SomeGame.exe' });
  await page.getByRole('button', { name: 'Ignore', exact: true }).click();
  await expect.poll(async () => (await calls(page, 'save_config')).length).toBeGreaterThan(0);
  expect((await calls(page, 'save_config')).at(-1)!.args.cfg.ignored_games).toContain('SomeGame.exe');
  await expect(page.getByText('Game not detected: SomeGame is not in your games list.')).toHaveCount(0);
});

test('game picker shows only big applications until asked for all', async ({ page }) => {
  await mockDesktop(page);
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await page.getByRole('tab', { name: 'Capture & games', exact: true }).click();
  await page.getByRole('button', { name: 'Choose running application', exact: true }).click();
  await expect(page.getByRole('button', { name: 'Add My New Game', exact: true })).toBeVisible();
  // RAM stays a filter/sort signal only: no MB pill in the list.
  await expect(page.getByText('1400 MB')).toHaveCount(0);
  await expect(page.getByText('fullscreen', { exact: true })).toBeVisible();
  await expect(page.getByRole('button', { name: 'Add Untitled - Notepad', exact: true })).toHaveCount(0);
  await page.getByRole('button', { name: 'Show all applications (1 hidden)', exact: true }).click();
  await expect(page.getByRole('button', { name: 'Add Untitled - Notepad', exact: true })).toBeVisible();
  await page.getByRole('button', { name: 'Show main applications only', exact: true }).click();
  await expect(page.getByRole('button', { name: 'Add Untitled - Notepad', exact: true })).toHaveCount(0);
});
