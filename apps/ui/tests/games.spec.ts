import { test, expect, type Page } from '@playwright/test';
import { clips as fixtureClips, mockDesktop } from './fixtures';

const calls = (page: Page, command: string) => page.evaluate(
  (name) => window.__uiCalls.filter((call) => call.command === name), command,
);

async function stubClipboard(page: Page) {
  await page.addInitScript(() => {
    const clipboard = {
      writeText: async (text: string) => {
        (window as unknown as { __copiedText?: string }).__copiedText = text;
      },
    };
    Object.defineProperty(navigator, 'clipboard', { value: clipboard, configurable: true });
  });
}

const copiedText = (page: Page) => page.evaluate(
  () => (window as unknown as { __copiedText?: string }).__copiedText,
);

test('adds a running game by its window title, prevents duplicates and only scans on request', async ({ page }, testInfo) => {
  // Library icons pre-cached so the icon backfill does not scan
  // on load; this test measures the picker's own scan discipline.
  const errors = await mockDesktop(page, { config: { game_icons: { 'rocketleague.exe': GAME_ICON, 'assettocorsa.exe': GAME_ICON } } });
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await page.getByRole('tab', { name: 'Capture & games', exact: true }).click();
  expect(await calls(page, 'list_capture_applications')).toHaveLength(0);
  await page.getByRole('button', { name: 'Choose running application', exact: true }).click();
  await expect(page.getByRole('button', { name: 'Rocket League already added' })).toBeDisabled();
  await page.getByRole('searchbox', { name: 'Search running applications' }).fill('new game');
  await expect(page.getByRole('button', { name: 'Rocket League already added' })).toHaveCount(0);
  await page.getByRole('button', { name: 'Add My New Game', exact: true }).click();
  await expect(page.getByRole('button', { name: 'My New Game already added' })).toBeDisabled();
  await expect(page.getByRole('button', { name: 'Remove NewGame-Win64-Shipping.exe', exact: true })).toBeVisible();
  await page.screenshot({ path: testInfo.outputPath('running-game-picker.png') });
  await expect(page.getByText('✓ Saved', { exact: true })).toBeVisible();
  await page.waitForTimeout(1100);
  expect(await calls(page, 'list_capture_applications')).toHaveLength(1);
  const saved = (await calls(page, 'save_config')).at(-1)!.args.cfg;
  expect(saved.games).toEqual(['RocketLeague.exe', 'cs2.exe', 'NewGame-Win64-Shipping.exe']);
  await page.keyboard.press('Escape');
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await page.getByRole('tab', { name: 'Capture & games', exact: true }).click();
  await expect(page.getByRole('button', { name: 'Remove NewGame-Win64-Shipping.exe', exact: true })).toBeVisible();
  expect(errors).toEqual([]);
});

test('browses for a game that is not running, handles cancellation and adds only the selected filename', async ({ page }) => {
  await mockDesktop(page, { pickedGame: null, config: { game_icons: { 'rocketleague.exe': GAME_ICON, 'assettocorsa.exe': GAME_ICON } } });
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await page.getByRole('tab', { name: 'Capture & games', exact: true }).click();
  await page.getByRole('button', { name: 'Browse game .exe', exact: true }).click();
  await expect.poll(async () => (await calls(page, 'pick_game_executable')).length).toBe(1);
  await expect(page.getByText('Games to capture (2)')).toBeVisible();
  await page.evaluate(() => {
    const original = window.__TAURI_INTERNALS__.invoke;
    window.__TAURI_INTERNALS__.invoke = (command, args) => command === 'pick_game_executable'
      ? Promise.resolve('OfflineGame.exe') : original(command, args);
  });
  await page.getByRole('button', { name: 'Browse game .exe', exact: true }).click();
  await expect(page.getByText('Games to capture (3)')).toBeVisible();
  await page.getByRole('button', { name: 'Browse game .exe', exact: true }).click();
  await expect(page.getByText('OfflineGame.exe is already in your games.')).toBeVisible();
  await expect(page.getByText('✓ Saved', { exact: true })).toBeVisible();
  expect((await calls(page, 'save_config')).at(-1)!.args.cfg.games).toEqual(['RocketLeague.exe', 'cs2.exe', 'OfflineGame.exe']);
  expect(await calls(page, 'list_capture_applications')).toHaveLength(0);
});

test('empty and failed lists offer refresh and file selection, and closing flushes additions', async ({ page }) => {
  const errors = await mockDesktop(page, { captureApplicationsError: true });
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await page.getByRole('tab', { name: 'Capture & games', exact: true }).click();
  await page.getByRole('button', { name: 'Choose running application', exact: true }).click();
  await expect(page.getByRole('alert')).toContainText('Could not load running applications');
  await page.evaluate(() => {
    const original = window.__TAURI_INTERNALS__.invoke;
    window.__TAURI_INTERNALS__.invoke = (command, args) => command === 'list_capture_applications'
      ? Promise.resolve([]) : original(command, args);
  });
  await page.locator('#running-game-picker').getByRole('button', { name: 'Refresh', exact: true }).click();
  await expect(page.getByText('No application windows found.', { exact: false })).toBeVisible();
  await expect(page.getByRole('alert')).toHaveCount(0);
  await page.getByRole('button', { name: 'Browse game .exe', exact: true }).click();
  await expect(page.getByRole('button', { name: 'Remove OfflineGame.exe', exact: true })).toBeVisible();
  const statusBeforeClose = (await calls(page, 'get_recorder_status')).length;
  await page.getByRole('button', { name: 'Close settings', exact: true }).click();
  await expect.poll(async () => (await calls(page, 'save_config')).length).toBeGreaterThan(0);
  await expect.poll(async () => (await calls(page, 'get_recorder_status')).length).toBeGreaterThan(statusBeforeClose);
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await page.getByRole('tab', { name: 'Capture & games', exact: true }).click();
  await expect(page.getByRole('button', { name: 'Remove OfflineGame.exe', exact: true })).toBeVisible();
  expect(errors).toEqual([]);
});

test('manual entry remains optional and rejects paths', async ({ page }) => {
  await mockDesktop(page);
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await page.getByRole('tab', { name: 'Capture & games', exact: true }).click();
  await page.getByText('Enter executable name manually', { exact: true }).click();
  await page.getByRole('textbox', { name: 'Add game executable', exact: true }).fill('C:\\Games\\Game.exe');
  await page.getByRole('button', { name: 'Add Game', exact: true }).click();
  await expect(page.getByRole('alert')).toContainText('Enter an executable filename');
  await page.getByRole('textbox', { name: 'Add game executable', exact: true }).fill('Emulator');
  await page.getByRole('button', { name: 'Add Game', exact: true }).click();
  await expect(page.getByRole('button', { name: 'Remove Emulator.exe', exact: true })).toBeVisible();
  // Settings autosaves; the feedback must not send the user hunting
  // for a Save button that does not exist.
  await expect(page.locator('.game-picker-feedback')).toContainText('Settings save automatically');
  await expect(page.getByText('Save settings to remember it')).toHaveCount(0);
  await expect(page.getByText('✓ Saved', { exact: true })).toBeVisible();
  expect((await calls(page, 'save_config')).at(-1)!.args.cfg.games).toContain('Emulator.exe');
});

const GAME_ICON = 'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==';

test('header says no game detected and Add game opens the picker popup', async ({ page }) => {
  const errors = await mockDesktop(page, {
    idle: true,
    captureApplications: [
      { exe: 'Brawlhalla.exe', title: 'Brawlhalla', memory_mb: 2442, fullscreen: true, big: true, icon: GAME_ICON },
    ],
  });
  await expect(page.getByText('No game detected', { exact: true })).toBeVisible();
  await page.getByRole('button', { name: 'Add game', exact: true }).click();
  await expect(page.getByRole('heading', { name: 'Add a game', exact: true })).toBeVisible();
  await expect(page.getByRole('searchbox', { name: 'Search running applications' })).toBeVisible();
  // The list shows icon, name, exe and the fullscreen badge — no RAM pill.
  await expect(page.getByText('fullscreen', { exact: true })).toBeVisible();
  await expect(page.getByText('2442 MB')).toHaveCount(0);
  await page.getByRole('button', { name: 'Add Brawlhalla', exact: true }).click();
  // The add persists through the config (with the cached icon), the
  // modal closes, and the header names the game now being buffered.
  await expect.poll(async () => (await calls(page, 'save_config')).length).toBeGreaterThan(0);
  const saved = (await calls(page, 'save_config')).at(-1)!.args.cfg;
  expect(saved.games).toContain('Brawlhalla.exe');
  expect(saved.game_icons).toEqual({ 'brawlhalla.exe': GAME_ICON });
  expect(await calls(page, 'add_game_to_recorder')).toHaveLength(0);
  await expect(page.getByRole('searchbox', { name: 'Search running applications' })).toHaveCount(0);
  await expect(page.getByText('ClipaAe recording — Brawlhalla', { exact: true })).toBeVisible();
  expect(errors).toEqual([]);
});

test('header add failure keeps the popup open with the error detail', async ({ page }) => {
  await mockDesktop(page, {
    idle: true,
    saveConfigError: true,
    captureApplications: [
      { exe: 'Brawlhalla.exe', title: 'Brawlhalla', memory_mb: 2442, fullscreen: true, big: true, icon: GAME_ICON },
    ],
  });
  await page.getByRole('button', { name: 'Add game', exact: true }).click();
  await page.getByRole('button', { name: 'Add Brawlhalla', exact: true }).click();
  // Inline error with the recorder/config detail; the modal stays open
  // and the settings-draft wording never appears in this flow.
  await expect(page.getByRole('alert')).toContainText('Disk full while writing config');
  await expect(page.getByRole('searchbox', { name: 'Search running applications' })).toBeVisible();
  await expect(page.getByText('Save settings to remember it')).toHaveCount(0);
  await expect(page.getByText('No game detected', { exact: true })).toBeVisible();
});

test('header reports the recorder offline after it stops answering', async ({ page }) => {
  await mockDesktop(page, { idle: true, statusDropsAfter: 2 });
  await expect(page.getByText('No game detected', { exact: true })).toBeVisible();
  await expect(page.getByText('Recorder offline', { exact: true })).toBeVisible({ timeout: 15000 });
  await expect(page.getByRole('button', { name: 'Add game', exact: true })).toHaveCount(0);
});

const manyGames = Array.from({ length: 36 }, (_, i) => `Game${String(i + 1).padStart(2, '0')}.exe`);

test('settings games list starts folded when long, expands with search and scroll', async ({ page }) => {
  await mockDesktop(page, { config: { games: manyGames, game_icons: { 'game07.exe': GAME_ICON } } });
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await page.getByRole('tab', { name: 'Capture & games', exact: true }).click();
  const toggle = page.getByRole('button', { name: 'Games to capture (36)', exact: true });
  await expect(toggle).toHaveAttribute('aria-expanded', 'false');
  await expect(page.getByRole('button', { name: 'Remove Game07.exe', exact: true })).toHaveCount(0);
  // Adding a game never requires expanding first.
  await expect(page.getByRole('button', { name: 'Choose running application', exact: true })).toBeVisible();
  await expect(page.getByRole('button', { name: 'Browse game .exe', exact: true })).toBeVisible();
  await toggle.click();
  await expect(toggle).toHaveAttribute('aria-expanded', 'true');
  await expect(page.getByRole('button', { name: 'Remove Game07.exe', exact: true })).toBeVisible();
  // The chip carries the cached real icon.
  await expect(page.locator('.game-chip', { hasText: 'Game07' }).locator('img.game-chip-icon')).toHaveAttribute('src', GAME_ICON);
  // Search narrows the chips; removing works from the filtered list.
  await page.getByRole('searchbox', { name: 'Search games…' }).fill('game07');
  await expect(page.locator('.game-chip')).toHaveCount(1);
  await page.getByRole('button', { name: 'Remove Game07.exe', exact: true }).click();
  await expect(page.getByRole('button', { name: 'Games to capture (35)', exact: true })).toBeVisible();
  await expect(page.getByText('No game matches that name.')).toBeVisible();
});

test('settings games list starts expanded when short', async ({ page }) => {
  await mockDesktop(page, { config: { games: ['One.exe', 'Two.exe', 'Three.exe', 'Four.exe', 'Five.exe'] } });
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await page.getByRole('tab', { name: 'Capture & games', exact: true }).click();
  await expect(page.getByRole('button', { name: 'Games to capture (5)', exact: true })).toHaveAttribute('aria-expanded', 'true');
  await expect(page.getByRole('button', { name: 'Remove Three.exe', exact: true })).toBeVisible();
  await expect(page.getByRole('searchbox', { name: 'Search games…' })).toHaveCount(0);
});

test('header names the detected game and hides Add game; screen mode never offers it', async ({ page }) => {
  await mockDesktop(page);
  await expect(page.getByText('ClipaAe recording — Rocket League', { exact: true })).toBeVisible();
  await expect(page.getByRole('button', { name: 'Add game', exact: true })).toHaveCount(0);
});

test('screen mode idle shows the display wait state without Add game', async ({ page }) => {
  await mockDesktop(page, { idle: true, config: { mode: 'ScreenCapture' } });
  await expect(page.getByText('Waiting for primary display', { exact: true })).toBeVisible();
  await expect(page.getByRole('button', { name: 'Add game', exact: true })).toHaveCount(0);
});

test('sidebar shows the cached real icon and falls back to the gamepad without one', async ({ page }) => {
  await mockDesktop(page, { config: { game_icons: { 'rocketleague.exe': GAME_ICON } } });
  const rocketLeague = page.locator('.sidebar-games .game-nav', { hasText: 'Rocket League' });
  await expect(rocketLeague.locator('img.sidebar-game-icon')).toHaveAttribute('src', GAME_ICON);
  const assetto = page.locator('.sidebar-games .game-nav', { hasText: 'Assetto Corsa' });
  await expect(assetto.locator('img')).toHaveCount(0);
  await expect(assetto.locator('svg')).toHaveCount(1);
});

test('a running game without a cached icon backfills it from the picker scan', async ({ page }) => {
  await mockDesktop(page, {
    captureApplications: [
      { exe: 'RocketLeague.exe', title: 'Rocket League', memory_mb: 1200, fullscreen: true, big: true, icon: GAME_ICON },
    ],
  });
  await expect.poll(async () => (await calls(page, 'save_config')).length).toBeGreaterThan(0);
  expect((await calls(page, 'save_config')).at(-1)!.args.cfg.game_icons).toEqual({ 'rocketleague.exe': GAME_ICON });
  const rocketLeague = page.locator('.sidebar-games .game-nav', { hasText: 'Rocket League' });
  await expect(rocketLeague.locator('img.sidebar-game-icon')).toHaveAttribute('src', GAME_ICON);
});

// Brawlhalla clips recorded outside the games list: the library knows
// the game, the config games list does not (the reported bug).
const brawlhallaClips = fixtureClips.slice(0, 2).map((clip) => ({ ...clip, game: 'Brawlhalla' }));

test('a library game outside the games list backfills its icon and keeps it after reopening', async ({ page }) => {
  const errors = await mockDesktop(page, {
    idle: true,
    clips: brawlhallaClips,
    captureApplications: [
      { exe: 'Brawlhalla.exe', title: 'Brawlhalla', memory_mb: 2442, fullscreen: true, big: true, icon: GAME_ICON },
    ],
  });
  // The library load resolves the running app and persists the icon.
  await expect.poll(async () => (await calls(page, 'save_config')).length).toBeGreaterThan(0);
  const saved = (await calls(page, 'save_config')).at(-1)!.args.cfg;
  expect(saved.games).not.toContain('Brawlhalla.exe');
  expect(saved.game_icons).toEqual({ 'brawlhalla.exe': GAME_ICON });
  const brawlhalla = page.locator('.sidebar-games .game-nav', { hasText: 'Brawlhalla' });
  await expect(brawlhalla.locator('img.sidebar-game-icon')).toHaveAttribute('src', GAME_ICON);
  // Reopen with the persisted config: the icon comes from the cache,
  // so no scan runs and the gamepad never shows.
  await mockDesktop(page, {
    idle: true,
    clips: brawlhallaClips,
    config: { game_icons: saved.game_icons },
    captureApplications: [
      { exe: 'Brawlhalla.exe', title: 'Brawlhalla', memory_mb: 2442, fullscreen: true, big: true, icon: GAME_ICON },
    ],
  });
  await expect(brawlhalla.locator('img.sidebar-game-icon')).toHaveAttribute('src', GAME_ICON);
  expect(await calls(page, 'list_capture_applications')).toHaveLength(0);
  expect(errors).toEqual([]);
});

test('a library game with no running app keeps the gamepad without errors', async ({ page }) => {
  const errors = await mockDesktop(page, {
    idle: true,
    clips: brawlhallaClips,
    captureApplications: [
      { exe: 'RocketLeague.exe', title: 'Rocket League', memory_mb: 1200, fullscreen: true, big: true, icon: GAME_ICON },
    ],
  });
  const brawlhalla = page.locator('.sidebar-games .game-nav', { hasText: 'Brawlhalla' });
  await expect(brawlhalla).toBeVisible();
  // The backfill scanned once, found no Brawlhalla window, and saved
  // nothing; the generic icon stays and nothing errors.
  await expect.poll(async () => (await calls(page, 'list_capture_applications')).length).toBe(1);
  await expect(brawlhalla.locator('img')).toHaveCount(0);
  await expect(brawlhalla.locator('svg')).toHaveCount(1);
  for (const call of await calls(page, 'save_config')) {
    expect(call.args.cfg.game_icons?.['brawlhalla.exe']).toBeUndefined();
  }
  expect(errors).toEqual([]);
});

test('the screen-recording target backfills its icon before any clip exists', async ({ page }) => {
  await mockDesktop(page, {
    screenTarget: 'Brawlhalla',
    config: { game_icons: { 'rocketleague.exe': GAME_ICON, 'assettocorsa.exe': GAME_ICON } },
    captureApplications: [
      { exe: 'Brawlhalla.exe', title: 'Brawlhalla', memory_mb: 2442, fullscreen: true, big: true, icon: GAME_ICON },
    ],
  });
  await expect.poll(async () => (await calls(page, 'save_config')).length).toBeGreaterThan(0);
  expect((await calls(page, 'save_config')).at(-1)!.args.cfg.game_icons)
    .toEqual({ 'rocketleague.exe': GAME_ICON, 'assettocorsa.exe': GAME_ICON, 'brawlhalla.exe': GAME_ICON });
});

test('icon backfill retries on the 30s cooldown instead of scanning in a loop', async ({ page }) => {
  await page.clock.install();
  await mockDesktop(page, {
    idle: true,
    clips: brawlhallaClips,
    captureApplications: [
      { exe: 'Brawlhalla.exe', title: 'Brawlhalla', memory_mb: 2442, fullscreen: true, big: true, icon: null },
    ],
  });
  await page.clock.fastForward(2_000);
  await expect.poll(async () => (await calls(page, 'list_capture_applications')).length).toBe(1);
  // Status polls keep landing, but the cooldown holds the scan back.
  await page.clock.fastForward(20_000);
  expect(await calls(page, 'list_capture_applications')).toHaveLength(1);
  // Once the cooldown expires, the tick retries exactly once more.
  await page.clock.fastForward(15_000);
  await expect.poll(async () => (await calls(page, 'list_capture_applications')).length).toBe(2);
  await page.clock.fastForward(10_000);
  expect(await calls(page, 'list_capture_applications')).toHaveLength(2);
});

const fortniteAdmin = {
  name: 'Fortnite',
  exe: 'FortniteClient-Win64-Shipping.exe',
  likely: false,
  ignore_key: 'fortniteclient-win64-shipping.exe',
};

test('admin game banner names the game, hides Add game and restarts as administrator', async ({ page }) => {
  const errors = await mockDesktop(page, { idle: true, adminGame: fortniteAdmin });
  await expect(page.getByText('Game running as administrator', { exact: true })).toBeVisible();
  await expect(page.getByText('Fortnite is running as administrator. With regular ClipaAe, the hotkey and capture do not work in this game.')).toBeVisible();
  await expect(page.getByText('Fortnite is running as administrator', { exact: true })).toBeVisible();
  await expect(page.getByRole('button', { name: 'Add game', exact: true })).toHaveCount(0);
  await page.getByRole('button', { name: 'Restart as administrator', exact: true }).click();
  await expect.poll(async () => (await calls(page, 'restart_as_administrator')).length).toBe(1);
  expect(errors).toEqual([]);
});

test('likely admin game banner uses the softer wording', async ({ page }) => {
  await mockDesktop(page, { idle: true, adminGame: { ...fortniteAdmin, likely: true } });
  await expect(page.getByText('Fortnite looks like it is running as administrator. With regular ClipaAe, the hotkey and capture may not work in this game.')).toBeVisible();
});

test('cancelling the admin restart shows a calm toast and keeps the banner', async ({ page }) => {
  await mockDesktop(page, { idle: true, adminGame: fortniteAdmin, adminRestartCancelled: true });
  await page.getByRole('button', { name: 'Restart as administrator', exact: true }).click();
  await expect(page.getByText('You cancelled \u2014 ClipaAe stays regular.')).toBeVisible();
  await expect(page.getByText('Game running as administrator', { exact: true })).toBeVisible();
});

test('ignoring an admin game persists the ignore key and clears the banner', async ({ page }) => {
  await mockDesktop(page, { idle: true, adminGame: fortniteAdmin });
  await page.getByRole('button', { name: 'Ignore', exact: true }).click();
  await expect.poll(async () => (await calls(page, 'save_config')).length).toBeGreaterThan(0);
  expect((await calls(page, 'save_config')).at(-1)!.args.cfg.ignored_admin_games).toContain('fortniteclient-win64-shipping.exe');
  await expect.poll(async () => (await calls(page, 'ignore_admin_game_in_recorder')).length).toBe(1);
  await expect(page.getByText('Game running as administrator', { exact: true })).toHaveCount(0);
  await expect(page.getByText('Fortnite ignored. ClipaAe will not warn about it again.')).toBeVisible();
});

test('elevated recorder shows the admin badge in the status pill', async ({ page }) => {
  await mockDesktop(page, { elevated: true });
  const badge = page.locator('.status-pill .admin-badge');
  await expect(badge).toBeVisible();
  await expect(badge).toHaveText('admin');
  await expect(badge).toHaveAttribute('aria-label', 'Running as administrator');
});

test('blocked publish banner shows the cause, the saved path and both actions', async ({ page }) => {
  const errors = await mockDesktop(page, {
    publishBlocked: { path: 'C:\\Users\\Test\\AppData\\Local\\ClipaAe\\pending\\clip.mp4', likely_admin: true },
  });
  await expect(page.getByText("Couldn't save the clip", { exact: true })).toBeVisible();
  await expect(page.getByText(/Windows denied writing to the clips folder/)).toBeVisible();
  await expect(page.getByText(/Your clip was saved at C:\\Users\\Test\\AppData\\Local\\ClipaAe\\pending\\clip\.mp4\./)).toBeVisible();
  await page.getByRole('button', { name: 'Restart as administrator', exact: true }).click();
  await expect.poll(async () => (await calls(page, 'restart_as_administrator')).length).toBe(1);
  expect(errors).toEqual([]);
});

test('blocked publish banner opens settings on the library tab', async ({ page }) => {
  await mockDesktop(page, { publishBlocked: { path: null, likely_admin: true } });
  await page.getByRole('button', { name: 'Open settings', exact: true }).click();
  await expect(page.getByRole('dialog')).toBeVisible();
  await expect(page.getByRole('tab', { name: 'Library', exact: true })).toHaveAttribute('aria-selected', 'true');
});

test('blocked publish banner can be dismissed', async ({ page }) => {
  await mockDesktop(page, { publishBlocked: { path: null, likely_admin: false } });
  await expect(page.getByText("Couldn't save the clip", { exact: true })).toBeVisible();
  await page.getByRole('button', { name: 'Dismiss', exact: true }).click();
  await expect(page.getByText("Couldn't save the clip", { exact: true })).toHaveCount(0);
});

test('legacy raw publish error is translated, never shown raw', async ({ page }) => {
  await mockDesktop(page, { statusError: 'Falha ao salvar o clip \u2014 publishing replay MP4: Acesso negado. (os error 5)' });
  await expect(page.getByText("Couldn't save the clip", { exact: true })).toBeVisible();
  await expect(page.getByText('Could not save the clip: Windows denied writing to the clips folder.')).toBeVisible();
  await expect(page.getByText(/publishing replay MP4/)).toHaveCount(0);
  await expect(page.getByText(/os error 5/)).toHaveCount(0);
});

test('config problem banner shows the human text and dismisses', async ({ page }) => {
  await mockDesktop(page, { configProblem: 'Your settings file could not be read. ClipaAe is using defaults for now.' });
  await expect(page.getByText('Your settings file could not be read. ClipaAe is using defaults for now.')).toBeVisible();
  await page.getByRole('button', { name: 'Dismiss', exact: true }).click();
  await expect(page.getByText('Your settings file could not be read. ClipaAe is using defaults for now.')).toHaveCount(0);
});

test('picker lists a minimized known game with badge, name fallback and hidden count', async ({ page }) => {
  const errors = await mockDesktop(page, {
    idle: true,
    config: { games: ['RocketLeague.exe'] },
    captureApplications: [
      // Minimized CS2: empty title, unreadable memory, not big. The
      // known-game rule keeps it in the initial list anyway.
      { exe: 'cs2.exe', title: '', memory_mb: 0, fullscreen: false, big: false, minimized: true, icon: null },
      { exe: 'notepad.exe', title: 'Untitled - Notepad', memory_mb: 12, fullscreen: false, big: false, icon: null },
    ],
  });
  await page.getByRole('button', { name: 'Add game', exact: true }).click();
  await expect(page.locator('.running-games strong', { hasText: 'Counter-Strike 2' })).toBeVisible();
  await expect(page.getByText('minimized', { exact: true })).toBeVisible();
  await expect(page.getByRole('button', { name: 'Show all applications (1 hidden)', exact: true })).toBeVisible();
  await expect(page.getByText('Untitled - Notepad', { exact: true })).toHaveCount(0);
  await page.getByRole('button', { name: 'Add Counter-Strike 2', exact: true }).click();
  await expect.poll(async () => (await calls(page, 'save_config')).length).toBeGreaterThan(0);
  expect((await calls(page, 'save_config')).at(-1)!.args.cfg.games).toContain('cs2.exe');
  expect(errors).toEqual([]);
});

test('picker show-all button names the hidden count and reveals them', async ({ page }) => {
  await mockDesktop(page, {
    idle: true,
    captureApplications: [
      { exe: 'Brawlhalla.exe', title: 'Brawlhalla', memory_mb: 2442, fullscreen: true, big: true, icon: null },
      { exe: 'notepad.exe', title: 'Untitled - Notepad', memory_mb: 12, fullscreen: false, big: false, icon: null },
      { exe: 'calc.exe', title: 'Calculator', memory_mb: 30, fullscreen: false, big: false, icon: null },
    ],
  });
  await page.getByRole('button', { name: 'Add game', exact: true }).click();
  const showAll = page.getByRole('button', { name: 'Show all applications (2 hidden)', exact: true });
  await expect(showAll).toBeVisible();
  await expect(page.getByText('Calculator', { exact: true })).toHaveCount(0);
  await showAll.click();
  await expect(page.getByText('Calculator', { exact: true })).toBeVisible();
  await expect(page.getByText('Untitled - Notepad', { exact: true })).toBeVisible();
  await expect(page.getByRole('button', { name: 'Show main applications only', exact: true })).toBeVisible();
});

test('picker recovery row adds a running known game whose window never appeared', async ({ page }) => {
  await stubClipboard(page);
  const errors = await mockDesktop(page, {
    idle: true,
    config: { games: ['RocketLeague.exe'] },
    captureApplications: [
      { exe: 'cs2.exe', title: 'Counter-Strike 2', memory_mb: 3000, fullscreen: false, big: true, minimized: false, window_missing: true, icon: null },
    ],
    detectionDiagnostic: 'RECOVERY-DIAGNOSTIC',
  });
  await page.getByRole('button', { name: 'Add game', exact: true }).click();
  await expect(page.getByText("Counter-Strike 2 is running, but its window didn't show up.", { exact: true })).toBeVisible();
  await page.getByRole('button', { name: 'Copy diagnostic', exact: true }).click();
  await expect(page.getByText('Detection diagnostic copied. Paste it in your report.')).toBeVisible();
  expect(await copiedText(page)).toBe('RECOVERY-DIAGNOSTIC');
  await page.getByRole('button', { name: 'Add cs2.exe anyway', exact: true }).click();
  await expect.poll(async () => (await calls(page, 'save_config')).length).toBeGreaterThan(0);
  expect((await calls(page, 'save_config')).at(-1)!.args.cfg.games).toContain('cs2.exe');
  expect(errors).toEqual([]);
});

test('header names a minimized game instead of no game detected', async ({ page }) => {
  const errors = await mockDesktop(page, {
    idle: true,
    detection: { kind: 'minimized_waiting', exe: 'cs2.exe', name: 'Counter-Strike 2', detail: null, reason: null },
  });
  await expect(page.getByText('Counter-Strike 2 is minimized — go back to the game to record', { exact: true })).toBeVisible();
  await expect(page.getByText('No game detected', { exact: true })).toHaveCount(0);
  await expect(page.getByRole('button', { name: 'Add game', exact: true })).toHaveCount(0);
  expect(errors).toEqual([]);
});

test('header offers an explicit add for a known game running outside the list', async ({ page }) => {
  const errors = await mockDesktop(page, {
    idle: true,
    config: { games: ['RocketLeague.exe'] },
    detection: { kind: 'known_game_not_listed', exe: 'cs2.exe', name: 'Counter-Strike 2', detail: null, reason: null },
    captureApplications: [
      { exe: 'cs2.exe', title: 'Counter-Strike 2', memory_mb: 3000, fullscreen: true, big: true, icon: null },
    ],
  });
  await expect(page.getByText('Counter-Strike 2 is running but not in your games', { exact: true })).toBeVisible();
  // Nothing was added silently before the click.
  expect(await calls(page, 'save_config')).toHaveLength(0);
  await page.getByRole('button', { name: 'Add Counter-Strike 2', exact: true }).click();
  await expect.poll(async () => (await calls(page, 'save_config')).length).toBeGreaterThan(0);
  expect((await calls(page, 'save_config')).at(-1)!.args.cfg.games).toContain('cs2.exe');
  await expect(page.getByText('ClipaAe recording — Counter-Strike 2', { exact: true })).toBeVisible();
  expect(errors).toEqual([]);
});

test('header names a detected-but-not-capturable game and copies its diagnostic', async ({ page }) => {
  await stubClipboard(page);
  const errors = await mockDesktop(page, {
    idle: true,
    detection: {
      kind: 'not_capturable', exe: 'cs2.exe', name: 'Counter-Strike 2',
      detail: 'CreateForWindow failed (HRESULT 0x80070005)', reason: 'capture_start_failed',
    },
    detectionDiagnostic: 'NOT-CAPTURABLE-DIAGNOSTIC',
  });
  await expect(page.getByText("Counter-Strike 2 was detected but can't be captured", { exact: true })).toBeVisible();
  await expect(page.locator('.status-pill')).toHaveAttribute('title', /HRESULT 0x80070005/);
  await page.getByRole('button', { name: 'Copy diagnostic', exact: true }).click();
  await expect(page.getByText('Detection diagnostic copied. Paste it in your report.')).toBeVisible();
  expect(await copiedText(page)).toBe('NOT-CAPTURABLE-DIAGNOSTIC');
  expect(await calls(page, 'get_detection_diagnostic')).toHaveLength(1);
  expect(errors).toEqual([]);
});
