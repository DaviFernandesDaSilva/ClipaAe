import { expect, test } from '@playwright/test';
import { mockDesktop } from './fixtures';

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
    await expect(page.getByRole('tab', { name: 'Clipping', exact: true })).toHaveAttribute('aria-selected', 'true');
    await expect(page.getByRole('radiogroup', { name: 'Replay length', exact: true })).toBeInViewport({ ratio: 1 });
    await expect(page.getByLabel('Save shortcut', { exact: true })).toBeInViewport({ ratio: 1 });
    await expect(page.getByRole('radio', { name: '1080p', exact: true })).toBeInViewport({ ratio: 1 });
    await expect(page.getByRole('radio', { name: '60 FPS', exact: true })).toBeInViewport({ ratio: 1 });
    await page.screenshot({ path: testInfo.outputPath(`clipping-${theme}.png`) });
    expect(await optionColors('#clip-mic-audio option')).toEqual(expected);
    await page.getByRole('tab', { name: 'Video recording', exact: true }).click();
    await expect(page.getByRole('tab', { name: 'Video recording', exact: true })).toHaveAttribute('aria-selected', 'true');
    await page.screenshot({ path: testInfo.outputPath(`recording-${theme}.png`) });
    expect(errors).toEqual([]);
  });
}

test('tab navigation and radio keys preserve drafts across categories and autosave them', async ({ page }) => {
  const errors = await mockDesktop(page, { config: { buffer_secs: 75 } });
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await expect(page.getByRole('radio', { name: '75s (custom)', exact: true })).toBeChecked();
  await page.getByRole('radio', { name: 'Native', exact: true }).check();
  await page.getByRole('radio', { name: '60 FPS', exact: true }).focus();
  await page.keyboard.press('ArrowRight');
  await expect(page.getByRole('radio', { name: '120 FPS', exact: true })).toBeChecked();
  await page.locator('#clip-mic-audio').selectOption('off');
  const clippingTab = page.getByRole('tab', { name: 'Clipping', exact: true });
  await clippingTab.focus();
  await page.keyboard.press('ArrowRight');
  await expect(page.getByRole('tab', { name: 'Video recording', exact: true })).toBeFocused();
  await page.getByRole('tab', { name: 'Video recording', exact: true }).focus();
  await page.keyboard.press('End');
  await expect(page.getByRole('tab', { name: 'General', exact: true })).toBeFocused();
  await page.getByRole('button', { name: 'Start recorder with Windows', exact: true }).click();
  await page.getByRole('tab', { name: 'General', exact: true }).focus();
  await page.keyboard.press('Home');
  await expect(clippingTab).toBeFocused();
  await expect(page.getByRole('radio', { name: '75s (custom)', exact: true })).toBeChecked();
  await expect(page.getByRole('radio', { name: 'Native', exact: true })).toBeChecked();
  await expect(page.getByText('✓ Saved', { exact: true })).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(page.getByRole('dialog')).toHaveCount(0);
  const savedCalls = await page.evaluate(() => window.__uiCalls.filter(call => call.command === 'save_config'));
  expect(savedCalls.at(-1)?.args.cfg).toMatchObject({ buffer_secs: 75, height: 0, fps: 120, mic_device: 'off', start_with_windows: true });
  await expect(page.locator('.top-right .meta-chip')).toHaveText('75s·Native·120fps');
  expect(errors).toEqual([]);
});

test('switching settings categories cancels shortcut listening and closing flushes pending save', async ({ page }) => {
  await mockDesktop(page);
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await page.getByRole('radio', { name: '120s', exact: true }).check();
  await page.getByLabel('Save shortcut', { exact: true }).click();
  await page.getByRole('tab', { name: 'Video recording', exact: true }).click();
  await page.getByRole('tab', { name: 'Clipping', exact: true }).click();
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

  await dialog.getByRole('radio', { name: '120 FPS', exact: true }).check();
  await expect(dialog.getByText('✓ Saved', { exact: true })).toBeVisible();
  const afterClip = await page.evaluate(() => window.__uiCalls.filter(call => call.command === 'save_config').at(-1)?.args.cfg);
  expect(afterClip.fps).toBe(120);
  expect(afterClip.recording?.fps).toBeUndefined();

  await dialog.getByRole('tab', { name: 'Video recording', exact: true }).click();
  const recPanel = dialog.locator('#settings-panel-recording');
  await expect(recPanel.getByRole('radio', { name: '120 FPS', exact: true })).toBeChecked();
  await recPanel.getByRole('radio', { name: '30 FPS', exact: true }).check();
  await expect(dialog.getByText('✓ Saved', { exact: true })).toBeVisible();
  const afterRecording = await page.evaluate(() => window.__uiCalls.filter(call => call.command === 'save_config').at(-1)?.args.cfg);
  expect(afterRecording.fps).toBe(120);
  expect(afterRecording.recording?.fps).toBe(30);

  await recPanel.getByRole('button', { name: 'Same as clips', exact: true }).first().click();
  await expect(recPanel.getByRole('radio', { name: '120 FPS', exact: true })).toBeChecked();
  await expect(dialog.getByText('✓ Saved', { exact: true })).toBeVisible();
  const afterReset = await page.evaluate(() => window.__uiCalls.filter(call => call.command === 'save_config').at(-1)?.args.cfg);
  expect(afterReset.fps).toBe(120);
  expect(afterReset.recording?.fps).toBeUndefined();
  expect(errors).toEqual([]);
});

test('pt-BR is the interface language and can switch to English', async ({ page }) => {
  await mockDesktop(page, { config: { language: 'pt-BR' } });
  await page.getByRole('button', { name: 'Configurações', exact: true }).click();
  await expect(page.getByRole('heading', { name: 'Configurações', exact: true })).toBeVisible();
  await expect(page.getByRole('tab', { name: 'Clips', exact: true })).toHaveAttribute('aria-selected', 'true');
  await page.getByRole('tab', { name: 'Geral', exact: true }).click();
  await page.getByLabel('Idioma', { exact: true }).selectOption('en');
  await expect(page.getByRole('heading', { name: 'Settings', exact: true })).toBeVisible();
  await expect(page.getByRole('tab', { name: 'Clipping', exact: true })).toBeVisible();
});

test('accent colour presets recolour the interface', async ({ page }) => {
  await mockDesktop(page);
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await page.getByRole('tab', { name: 'General', exact: true }).click();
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
  await page.getByRole('tab', { name: 'General', exact: true }).click();
  const clipperToggle = page.getByRole('button', { name: 'Start the clipper when ClipaAe opens' });
  await expect(clipperToggle).toHaveAttribute('aria-pressed', 'true');
  await clipperToggle.click();
  await expect(clipperToggle).toHaveAttribute('aria-pressed', 'false');
  await page.getByRole('button', { name: 'Export diagnostic logs' }).click();
  await expect(page.getByText(/Saved to .*clipaae-diagnostico/)).toBeVisible();
  await expect(page.getByRole('button', { name: 'Show file' })).toBeVisible();
});
