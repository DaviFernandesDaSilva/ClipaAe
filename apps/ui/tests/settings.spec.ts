import { readFileSync } from 'node:fs';
import { expect, test, type Page } from '@playwright/test';
import { mockDesktop } from './fixtures';

const APP_VERSION = JSON.parse(readFileSync(new URL('../package.json', import.meta.url), 'utf8')).version as string;

const calls = (page: Page, command: string) => page.evaluate(
  (name) => window.__uiCalls.filter((call) => call.command === name), command,
);

test('toolbar keeps folder, refresh, current clip properties and Settings in order', async ({ page }) => {
  await mockDesktop(page, { config: { buffer_secs: 90, height: 0, fps: 144, hotkey: 'Ctrl+K' } });
  const toolbar = page.locator('.top-right');
  await expect(toolbar.getByRole('button')).toHaveCount(3);
  await expect(toolbar.locator(':scope > *')).toHaveCount(4);
  await expect(toolbar.locator(':scope > *').nth(0)).toHaveAccessibleName('Open clips folder');
  await expect(toolbar.locator(':scope > *').nth(1)).toHaveAccessibleName('Rescan clips folder');
  await expect(toolbar.locator(':scope > *').nth(2)).toHaveText('90s·Native·144fps');
  await expect(toolbar.locator(':scope > *').nth(3)).toHaveAccessibleName('Settings');
  await expect(toolbar.getByText('Ctrl+K', { exact: true })).toHaveCount(0);
});

for (const theme of ['light', 'dark'] as const) {
  test(`${theme} settings show clipping essentials first and theme native menu options`, async ({ page }, testInfo) => {
    await page.setViewportSize({ width: 1020, height: 660 });
    await page.emulateMedia({ colorScheme: theme });
    const errors = await mockDesktop(page);
    const optionColors = async (selector: string) => page.locator(selector).first().evaluate((option) => {
      const style = getComputedStyle(option);
      return { background: style.backgroundColor, color: style.color, scheme: style.colorScheme };
    });
    const expected = theme === 'dark'
      ? { background: 'rgb(32, 36, 43)', color: 'rgb(236, 235, 243)', scheme: 'dark' }
      : { background: 'rgb(245, 244, 249)', color: 'rgb(12, 18, 12)', scheme: 'light' };
    expect(await optionColors('select[aria-label="Sort clips"] option')).toEqual(expected);
    // Sorting remains usable after changing the native menu palette.
    await page.getByLabel('Sort clips').selectOption('Oldest');
    await expect(page.getByLabel('Sort clips')).toHaveValue('Oldest');
    await page.getByRole('button', { name: 'Settings', exact: true }).click();
    await expect(page.getByRole('tab', { name: 'Clip', exact: true })).toHaveAttribute('aria-selected', 'true');
    await expect(page.getByRole('radiogroup', { name: 'Replay length', exact: true })).toBeInViewport({ ratio: 1 });
    await expect(page.getByLabel('Save shortcut', { exact: true })).toBeInViewport({ ratio: 1 });
    await expect(page.getByRole('radio', { name: '1080p', exact: true })).toBeInViewport({ ratio: 1 });
    await expect(page.getByRole('radio', { name: '60 FPS', exact: true })).toBeInViewport({ ratio: 1 });
    await expect(page.getByRole('radiogroup', { name: 'Recording quality', exact: true })).toBeVisible();
    await expect(page.getByRole('radio', { name: /Balanced/ })).toBeChecked();
    await page.getByRole('radio', { name: /Economy/ }).check();
    await expect(page.getByRole('radio', { name: /Economy/ })).toBeChecked();
    await page.screenshot({ path: testInfo.outputPath(`clipping-${theme}.png`) });
    expect(await optionColors('#clip-mic-audio option')).toEqual(expected);
    await page.getByRole('tab', { name: 'Recording', exact: true }).click();
    await expect(page.getByRole('tab', { name: 'Recording', exact: true })).toHaveAttribute('aria-selected', 'true');
    await page.screenshot({ path: testInfo.outputPath(`recording-${theme}.png`) });
    expect(errors).toEqual([]);
  });
}

test('tab navigation and radio keys preserve drafts across categories and autosave them', async ({ page }) => {
  const errors = await mockDesktop(page, { config: { buffer_secs: 75 } });
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await expect(page.getByRole('radio', { name: '75s (custom)', exact: true })).toBeChecked();
  await page.getByRole('radio', { name: 'Native', exact: true }).check();
  await page.getByRole('radio', { name: '30 FPS', exact: true }).focus();
  await page.keyboard.press('ArrowRight');
  await expect(page.getByRole('radio', { name: '45 FPS', exact: true })).toBeChecked();
  await page.locator('#clip-mic-audio').selectOption('off');
  const clippingTab = page.getByRole('tab', { name: 'Clip', exact: true });
  await clippingTab.focus();
  await page.keyboard.press('ArrowDown');
  await expect(page.getByRole('tab', { name: 'Recording', exact: true })).toBeFocused();
  await page.getByRole('tab', { name: 'Recording', exact: true }).focus();
  await page.keyboard.press('End');
  await expect(page.getByRole('tab', { name: 'Support', exact: true })).toBeFocused();
  await page.getByRole('tab', { name: 'Startup', exact: true }).click();
  await page.getByRole('button', { name: 'Start recorder with Windows', exact: true }).click();
  await page.getByRole('tab', { name: 'Startup', exact: true }).focus();
  await page.keyboard.press('Home');
  await expect(clippingTab).toBeFocused();
  await expect(page.getByRole('radio', { name: '75s (custom)', exact: true })).toBeChecked();
  await expect(page.getByRole('radio', { name: 'Native', exact: true })).toBeChecked();
  await expect(page.getByText('✓ Saved', { exact: true })).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(page.getByRole('dialog')).toHaveCount(0);
  const savedCalls = await page.evaluate(() => window.__uiCalls.filter(call => call.command === 'save_config'));
  expect(savedCalls.at(-1)?.args.cfg).toMatchObject({ buffer_secs: 75, height: 0, fps: 45, mic_device: 'off', start_with_windows: true });
  await expect(page.locator('.top-right .meta-chip')).toHaveText('75s·Native·45fps');
  expect(errors).toEqual([]);
});

test('a failed settings save shows the reason visibly, not only on hover', async ({ page }) => {
  await mockDesktop(page, { saveConfigError: true });
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await page.getByRole('radio', { name: '120s', exact: true }).check();
  const banner = page.locator('.settings-save-error-banner');
  await expect(banner).toBeVisible();
  await expect(banner).toContainText('Disk full while writing config');
  await expect(page.getByRole('button', { name: 'Retry', exact: true })).toBeVisible();
});

test('closing settings with a failing pending save keeps the modal and its error', async ({ page }) => {
  await mockDesktop(page, { saveConfigError: true });
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await page.getByRole('radio', { name: '120s', exact: true }).check();
  await page.getByRole('button', { name: 'Close settings', exact: true }).click();
  await expect(page.getByRole('dialog')).toBeVisible();
  await expect(page.locator('.settings-save-error-banner')).toContainText('Disk full while writing config');
});

test('closing settings with an audio review pending warns before discarding edits', async ({ page }) => {
  await mockDesktop(page, { config: { audio_mode: 'Applications', chat_application: 'bad/name' } });
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await page.getByRole('radio', { name: '120s', exact: true }).check();
  await page.getByRole('button', { name: 'Close settings', exact: true }).click();
  await expect(page.getByRole('dialog')).toBeVisible();
  await expect(page.getByText(/discards those changes/)).toBeVisible();
  await page.getByRole('button', { name: 'Close and discard', exact: true }).click();
  await expect(page.getByRole('dialog')).toHaveCount(0);
  const saves = await page.evaluate(() => window.__uiCalls.filter(call => call.command === 'save_config'));
  expect(saves.some(call => call.args.cfg.buffer_secs === 120)).toBe(false);
});

test('a bare F-key can be captured as a shortcut without modifiers', async ({ page }) => {
  await mockDesktop(page);
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await page.getByLabel('Save shortcut', { exact: true }).click();
  await page.keyboard.press('F9');
  await expect(page.getByLabel('Save shortcut', { exact: true })).toContainText('F9');
  await expect.poll(async () => {
    const calls = await page.evaluate(() => window.__uiCalls.filter(call => call.command === 'save_config'));
    return calls.at(-1)?.args.cfg.hotkey;
  }).toBe('F9');
});

test('switching settings categories cancels shortcut listening and closing flushes pending save', async ({ page }) => {
  await mockDesktop(page);
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await page.getByRole('radio', { name: '120s', exact: true }).check();
  await page.getByLabel('Save shortcut', { exact: true }).click();
  await page.getByRole('tab', { name: 'Recording', exact: true }).click();
  await page.getByRole('tab', { name: 'Clip', exact: true }).click();
  await expect(page.getByLabel('Save shortcut', { exact: true })).toContainText('Alt+S');
  await page.keyboard.press('Escape');
  await expect(page.getByRole('dialog')).toHaveCount(0);
  await expect.poll(async () => {
    const calls = await page.evaluate(() => window.__uiCalls.filter(call => call.command === 'save_config'));
    return calls.at(-1)?.args.cfg.buffer_secs;
  }).toBe(120);
});

test('clipping and video recording profiles save independently and support Same as clips reset', async ({ page }) => {
  const errors = await mockDesktop(page);
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  const dialog = page.getByRole('dialog');

  await dialog.getByRole('radio', { name: '45 FPS', exact: true }).check();
  await expect(dialog.getByText('✓ Saved', { exact: true })).toBeVisible();
  const afterClip = await page.evaluate(() => window.__uiCalls.filter(call => call.command === 'save_config').at(-1)?.args.cfg);
  expect(afterClip.fps).toBe(45);
  expect(afterClip.recording?.fps).toBeUndefined();

  await dialog.getByRole('tab', { name: 'Recording', exact: true }).click();
  const recPanel = dialog.locator('#settings-panel-recording');
  await expect(recPanel.getByRole('radio', { name: '45 FPS', exact: true })).toBeChecked();
  await recPanel.getByRole('radio', { name: '30 FPS', exact: true }).check();
  await expect(dialog.getByText('✓ Saved', { exact: true })).toBeVisible();
  const afterRecording = await page.evaluate(() => window.__uiCalls.filter(call => call.command === 'save_config').at(-1)?.args.cfg);
  expect(afterRecording.fps).toBe(45);
  expect(afterRecording.recording?.fps).toBe(30);

  await recPanel.getByRole('button', { name: 'Same as clips', exact: true }).first().click();
  await expect(recPanel.getByRole('radio', { name: '45 FPS', exact: true })).toBeChecked();
  await expect(dialog.getByText('✓ Saved', { exact: true })).toBeVisible();
  const afterReset = await page.evaluate(() => window.__uiCalls.filter(call => call.command === 'save_config').at(-1)?.args.cfg);
  expect(afterReset.fps).toBe(45);
  expect(afterReset.recording?.fps).toBeUndefined();
  expect(errors).toEqual([]);
});

test('pt-BR is the interface language and can switch to English', async ({ page }) => {
  await mockDesktop(page, { config: { language: 'pt-BR' } });
  await page.getByRole('button', { name: 'Configurações', exact: true }).click();
  await expect(page.getByRole('heading', { name: 'Configurações', exact: true })).toBeVisible();
  await expect(page.getByRole('tab', { name: 'Clip', exact: true })).toHaveAttribute('aria-selected', 'true');
  await page.getByRole('tab', { name: 'Aparência', exact: true }).click();
  await page.getByLabel('Idioma', { exact: true }).selectOption('en');
  await expect(page.getByRole('heading', { name: 'Settings', exact: true })).toBeVisible();
  await expect(page.getByRole('tab', { name: 'Clip', exact: true })).toBeVisible();
});

test('accent colour presets recolour the interface', async ({ page }) => {
  await mockDesktop(page);
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await page.getByRole('tab', { name: 'Appearance', exact: true }).click();
  await page.getByRole('button', { name: 'Blue', exact: true }).click();
  const accentBase = await page.evaluate(() =>
    getComputedStyle(document.documentElement).getPropertyValue('--accent-base').trim());
  expect(accentBase).toBe('#1971c2');
  const primary = await page.evaluate(() =>
    getComputedStyle(document.documentElement).getPropertyValue('--primary').trim());
  expect(primary).toBe('#1971c2');
  await page.getByRole('button', { name: 'Red', exact: true }).click();
  const restored = await page.evaluate(() =>
    getComputedStyle(document.documentElement).getPropertyValue('--accent-base').trim());
  expect(restored).toBe('#c20114');
});

test('clipper autostart toggle and diagnostics export work', async ({ page }) => {
  await mockDesktop(page);
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await page.getByRole('tab', { name: 'Startup', exact: true }).click();
  const clipperToggle = page.getByRole('button', { name: 'Start the clipper when ClipaAe opens' });
  await expect(clipperToggle).toHaveAttribute('aria-pressed', 'true');
  await clipperToggle.click();
  await expect(clipperToggle).toHaveAttribute('aria-pressed', 'false');
  await page.getByRole('tab', { name: 'Support', exact: true }).click();
  await page.getByRole('button', { name: 'Export diagnostic logs' }).click();
  await expect(page.getByText(/Saved to .*clipaae-diagnostico/)).toBeVisible();
  await expect(page.getByRole('button', { name: 'Show file' })).toBeVisible();
});

test('first-run onboarding walks through the essentials and saves them', async ({ page }) => {
  await mockDesktop(page, { config: { onboarding_done: false } });
  await expect(page.getByRole('heading', { name: 'Welcome to ClipaAe!' })).toBeVisible();
  await expect(page.getByText(/idealized and developed by Davi Fernandes/)).toBeVisible();
  await page.getByRole('button', { name: 'Get started' }).click();
  await page.locator('#onboarding-hotkey').click();
  await page.keyboard.press('Alt+F9');
  await expect(page.locator('#onboarding-hotkey')).toContainText('Alt+F9');
  await page.getByRole('radio', { name: '30s', exact: true }).click();
  await page.getByRole('button', { name: 'Continue' }).click();
  await page.getByRole('button', { name: 'Blue' }).click();
  await page.getByRole('button', { name: 'Continue' }).click();
  await expect(page.getByText(/Press Alt\+F9 in game to save the last 30 seconds/)).toBeVisible();
  await page.getByRole('button', { name: 'Start clipping' }).click();
  await expect(page.getByRole('heading', { name: 'Welcome to ClipaAe!' })).toBeHidden();
  const accentBase = await page.evaluate(() =>
    getComputedStyle(document.documentElement).getPropertyValue('--accent-base').trim());
  expect(accentBase).toBe('#1971c2');
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await expect(page.getByRole('radio', { name: '30s', exact: true })).toBeChecked();
});

test('first-run onboarding can be skipped', async ({ page }) => {
  await mockDesktop(page, { config: { onboarding_done: false } });
  await expect(page.getByRole('heading', { name: 'Welcome to ClipaAe!' })).toBeVisible();
  await page.getByRole('button', { name: 'Skip' }).click();
  await expect(page.getByRole('heading', { name: 'Welcome to ClipaAe!' })).toBeHidden();
  await expect(page.getByRole('button', { name: 'Settings', exact: true })).toBeVisible();
});

test('a failed onboarding save explains itself inside the modal', async ({ page }) => {
  await mockDesktop(page, { saveConfigError: true, config: { onboarding_done: false } });
  const dialog = page.getByRole('dialog');
  await expect(page.getByRole('heading', { name: 'Welcome to ClipaAe!' })).toBeVisible();
  await page.getByRole('button', { name: 'Skip' }).click();
  await expect(dialog.getByRole('alert')).toContainText('Disk full while writing config');
  await expect(page.getByRole('heading', { name: 'Welcome to ClipaAe!' })).toBeVisible();
  await expect(page.getByRole('button', { name: 'Skip' })).toBeEnabled();
});

test('onboarding does not close on backdrop click or Escape', async ({ page }) => {
  await mockDesktop(page, { config: { onboarding_done: false } });
  await expect(page.getByRole('heading', { name: 'Welcome to ClipaAe!' })).toBeVisible();
  await page.mouse.click(8, 8);
  await page.keyboard.press('Escape');
  await expect(page.getByRole('heading', { name: 'Welcome to ClipaAe!' })).toBeVisible();
  await page.getByRole('button', { name: 'Skip' }).click();
  await expect(page.getByRole('heading', { name: 'Welcome to ClipaAe!' })).toBeHidden();
});

test('support tab opens WhatsApp feedback with a prefilled message', async ({ page }) => {
  await mockDesktop(page);
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await page.getByRole('tab', { name: 'Support', exact: true }).click();
  await page.getByRole('button', { name: 'Send a suggestion' }).click();
  await expect.poll(() => calls(page, 'plugin:opener|open_url')).toHaveLength(1);
  const first = (await calls(page, 'plugin:opener|open_url'))[0];
  expect(first.args.url).toContain('https://wa.me/5588992597379?text=');
  expect(decodeURIComponent(first.args.url)).toContain(`suggestion for ClipaAe (v${APP_VERSION})`);
  await page.getByRole('button', { name: 'Report a problem' }).click();
  await expect.poll(() => calls(page, 'plugin:opener|open_url')).toHaveLength(2);
  const second = (await calls(page, 'plugin:opener|open_url'))[1];
  expect(decodeURIComponent(second.args.url)).toContain('diagnostics zip');
});

test('overlay notice settings save and preview', async ({ page }) => {
  await mockDesktop(page);
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await page.getByRole('tab', { name: 'Notifications', exact: true }).click();
  await expect(page.getByLabel('On-screen notice')).toHaveAttribute('aria-pressed', 'true');
  await page.getByLabel('Position').selectOption('bottom_left');
  await page.getByLabel('Duration').selectOption('5');
  await page.getByRole('button', { name: 'Test notice' }).click();
  await expect.poll(() => calls(page, 'preview_overlay')).toHaveLength(1);
  await expect.poll(() => calls(page, 'save_config')).not.toHaveLength(0);
  const saves = await calls(page, 'save_config');
  const last = saves[saves.length - 1].args.cfg;
  expect(last.overlay_position).toBe('bottom_left');
  expect(last.overlay_duration_secs).toBe(5);
  expect(last.overlay_enabled).toBe(true);
});

test('clip file name pattern previews and saves', async ({ page }) => {
  await mockDesktop(page);
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await expect(page.getByText(/ClipaAe_Counter-Strike_2_\d{2}_\d{2}_\d{2}_\d{2}_\d{4}\.mp4/)).toBeVisible();
  await page.getByLabel('Clip file name').fill('MeuClip_{jogo}_{dia}-{mes}');
  await expect(page.getByText(/MeuClip_Counter-Strike_2_\d{2}-\d{2}\.mp4/)).toBeVisible();
  await page.getByRole('button', { name: /\{segundo\}/ }).click();
  await expect(page.getByLabel('Clip file name')).toHaveValue('MeuClip_{jogo}_{dia}-{mes}{segundo}');
  await expect.poll(() => calls(page, 'save_config')).not.toHaveLength(0);
  const saves = await calls(page, 'save_config');
  expect(saves[saves.length - 1].args.cfg.clip_filename_pattern).toBe('MeuClip_{jogo}_{dia}-{mes}{segundo}');
});

test('anonymous usage statistics toggle saves telemetry_enabled and survives reopening settings', async ({ page }) => {
  const errors = await mockDesktop(page);
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await page.getByRole('tab', { name: 'Support', exact: true }).click();
  await expect(page.getByRole('heading', { name: 'Usage statistics', exact: true })).toBeVisible();
  await expect(page.getByText(/Never sent: name, email, games, files, clip content or IP\./)).toBeVisible();
  const toggle = page.getByRole('button', { name: 'Send anonymous usage statistics', exact: true });
  await expect(toggle).toHaveAttribute('aria-pressed', 'true');
  await toggle.click();
  await expect(toggle).toHaveAttribute('aria-pressed', 'false');
  await expect.poll(async () => (await calls(page, 'save_config')).at(-1)?.args.cfg.telemetry_enabled).toBe(false);
  // The install code round-trips untouched through the save.
  expect((await calls(page, 'save_config')).at(-1)?.args.cfg.install_id).toBe('test-install-id');
  await page.keyboard.press('Escape');
  await expect(page.getByRole('dialog')).toHaveCount(0);
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await page.getByRole('tab', { name: 'Support', exact: true }).click();
  await expect(page.getByRole('button', { name: 'Send anonymous usage statistics', exact: true })).toHaveAttribute('aria-pressed', 'false');
  expect(errors).toEqual([]);
});

test('usage statistics toggle starts off when the config says so and the privacy link opens externally', async ({ page }) => {
  await mockDesktop(page, { config: { telemetry_enabled: false } });
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await page.getByRole('tab', { name: 'Support', exact: true }).click();
  const toggle = page.getByRole('button', { name: 'Send anonymous usage statistics', exact: true });
  await expect(toggle).toHaveAttribute('aria-pressed', 'false');
  await toggle.click();
  await expect(toggle).toHaveAttribute('aria-pressed', 'true');
  await expect.poll(async () => (await calls(page, 'save_config')).at(-1)?.args.cfg.telemetry_enabled).toBe(true);
  await expect(page.getByText(/The numbers stay in a private developer dashboard\./)).toBeVisible();
  await page.getByRole('button', { name: 'See how privacy works' }).click();
  await expect.poll(() => calls(page, 'plugin:opener|open_url')).toHaveLength(1);
  expect((await calls(page, 'plugin:opener|open_url'))[0].args.url).toBe('https://clipaae.vercel.app/stats.html#privacidade');
});

test('usage statistics texts are in pt-BR', async ({ page }) => {
  await mockDesktop(page, { config: { language: 'pt-BR' } });
  await page.getByRole('button', { name: 'Configurações', exact: true }).click();
  await page.getByRole('tab', { name: 'Suporte', exact: true }).click();
  await expect(page.getByRole('button', { name: 'Enviar estatísticas anônimas de uso', exact: true })).toHaveAttribute('aria-pressed', 'true');
  await expect(page.getByText(/Nunca enviado: nome, email, jogos, arquivos, conteúdo dos clips ou IP\./)).toBeVisible();
  await expect(page.getByText(/Os números ficam num painel privado do desenvolvedor\./)).toBeVisible();
  await expect(page.getByRole('button', { name: 'Ver como funciona a privacidade' })).toBeVisible();
});

test('open as administrator toggle saves open_as_administrator', async ({ page }) => {
  const errors = await mockDesktop(page);
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await page.getByRole('tab', { name: 'Startup', exact: true }).click();
  const toggle = page.getByRole('button', { name: 'Open ClipaAe as administrator', exact: true });
  await expect(toggle).toHaveAttribute('aria-pressed', 'false');
  await expect(page.getByText('Asks for UAC on every launch. Dragging files from Explorer into the window stops working.')).toBeVisible();
  await toggle.click();
  await expect(toggle).toHaveAttribute('aria-pressed', 'true');
  await expect.poll(async () => (await calls(page, 'save_config')).at(-1)?.args.cfg.open_as_administrator).toBe(true);
  expect(errors).toEqual([]);
});
