import { test, expect } from '@playwright/test';
import { mockDesktop } from './fixtures';

test('recording controls appear promptly after the recorder delivers its first frame', async ({ page }) => {
  await page.clock.install();
  await mockDesktop(page, { config: { mode: 'ScreenCapture' }, recordingStartDelay: 300 });
  await page.getByRole('button', { name: 'Record Screen', exact: true }).click();
  await expect(page.getByRole('status')).toHaveText('Starting recording...');
  await page.clock.runFor(600);
  await expect(page.getByRole('button', { name: 'Pause Recording', exact: true })).toBeVisible({ timeout: 200 });
  expect(await page.getByLabel('System', { exact: true }).evaluate((meter: HTMLMeterElement) => meter.value)).toBeGreaterThan(0);

  await page.evaluate(() => {
    const bridge = window.__TAURI_INTERNALS__;
    const invoke = bridge.invoke;
    let misses = 2;
    bridge.invoke = async (command, args) => {
      const result = await invoke(command, args);
      if (command === 'get_recorder_status' && misses-- > 0) return null;
      return result;
    };
  });
  await page.clock.runFor(120);
  await expect(page.getByRole('button', { name: 'Pause Recording', exact: true })).toBeVisible({ timeout: 200 });
});

test('manual screen recording starts offline and adds its MP4 to the library after stopping', async ({ page }) => {
  const errors = await mockDesktop(page, { empty: true, offline: true, config: { mode: 'ScreenCapture' } });
  await expect(page.getByRole('button', { name: 'Start Clipper', exact: true })).toBeVisible();
  await page.getByRole('button', { name: 'Record Screen', exact: true }).click();
  await expect(page.getByRole('button', { name: 'Start Clipper', exact: true })).toBeEnabled();
  await expect(page.getByRole('button', { name: 'Games', exact: true })).toBeDisabled();
  // A disabled mode switch must say why, not just refuse clicks.
  await expect(page.getByRole('button', { name: 'Games', exact: true })).toHaveAttribute('title', 'Stop the recording before changing its source.');
  await expect(page.getByRole('button', { name: 'Screen', exact: true })).toHaveAttribute('title', 'Stop the recording before changing its source.');
  await expect(page.getByRole('button', { name: 'Open Screen Recording', exact: true })).toHaveCount(0);
  await page.getByRole('button', { name: 'Pause Recording', exact: true }).click();
  await page.getByRole('button', { name: 'Resume Recording', exact: true }).click();
  await page.getByRole('button', { name: 'Stop Recording', exact: true }).click();
  await expect(page.getByRole('button', { name: 'Saving Recording...' })).toBeDisabled();
  await expect(page.getByRole('button', { name: 'Open Screen Recording', exact: true })).toBeVisible();
  await expect(page.getByRole('button', { name: 'Record Screen', exact: true })).toBeEnabled();
  expect(await page.evaluate(() => window.__uiCalls.filter(call => call.command === 'set_screen_recording').map(call => call.args.enabled))).toEqual([true, false]);
  expect(errors).toEqual([]);
});

test('status polling slows down when recording is paused or the library is hidden', async ({ page }) => {
  await page.clock.install();
  await mockDesktop(page, { config: { mode: 'ScreenCapture' } });
  await page.getByRole('button', { name: 'Record Screen', exact: true }).click();
  const pause = page.getByRole('button', { name: 'Pause Recording', exact: true });
  await expect(pause).toBeEnabled();
  const statusRequests = () => page.evaluate(() => window.__uiCalls.filter(call => call.command === 'get_recorder_status').length);
  const requestsOverHalfSecond = async () => {
    const before = await statusRequests();
    await page.clock.runFor(500);
    return (await statusRequests()) - before;
  };
  expect(await requestsOverHalfSecond()).toBeGreaterThanOrEqual(4);

  await pause.click();
  const resume = page.getByRole('button', { name: 'Resume Recording', exact: true });
  await expect(resume).toBeEnabled();
  expect(await requestsOverHalfSecond()).toBeLessThanOrEqual(1);

  await resume.click();
  await expect(pause).toBeEnabled();
  await page.evaluate(() => {
    Object.defineProperty(document, 'hidden', { configurable: true, value: true });
    document.dispatchEvent(new Event('visibilitychange'));
  });
  expect(await requestsOverHalfSecond()).toBeLessThanOrEqual(1);
});

test('Windows screen mode persists and explains full display and audio capture', async ({ page }) => {
  const errors = await mockDesktop(page);
  const modes = page.getByRole('group', { name: 'Capture Mode' });
  await expect(page.getByRole('button', { name: 'Record Game', exact: true })).toBeVisible();
  await expect(modes.getByRole('button', { name: 'Window', exact: true })).toHaveCount(0);
  await modes.getByRole('button', { name: 'Screen', exact: true }).click();
  await expect(modes.getByRole('button', { name: 'Screen', exact: true })).toHaveAttribute('aria-pressed', 'true');
  await expect(page.getByRole('button', { name: 'Record Screen', exact: true })).toBeVisible();
  await expect(page.getByText('Capture mode: Screen', { exact: true })).toBeVisible();
  await expect(page.getByText('Capture mode: Active Window', { exact: true })).toHaveCount(0);
  expect(await page.evaluate(() => window.__uiCalls.find(call => call.command === 'save_config')?.args.cfg.mode)).toBe('ScreenCapture');
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await expect(page.getByRole('radiogroup', { name: 'Output resolution', exact: true })).toBeVisible();
  await expect(page.getByRole('radiogroup', { name: 'Recording resolution', exact: true })).toHaveCount(0);
  const clipPanel = page.locator('#settings-panel-clipping');
  await expect(clipPanel.getByLabel('System audio', { exact: true })).toBeVisible();
  await expect(clipPanel.getByLabel('Recording playback device', { exact: true })).toHaveCount(0);
  await clipPanel.getByRole('button', { name: 'Use applications', exact: true }).click();
  await expect(clipPanel.getByText('In screen capture, a known game in front is recorded from the game itself', { exact: false })).toBeVisible();
  await expect(clipPanel.getByText('the separate chat track turns off so chat is not recorded twice', { exact: false })).toBeVisible();
  await expect(clipPanel.getByRole('button', { name: 'System sound', exact: true })).toHaveAttribute('aria-pressed', 'true');
  await page.getByRole('tab', { name: 'Capture & games', exact: true }).click();
  await expect(page.getByRole('radiogroup', { name: 'Capture mode', exact: true }).getByRole('radio', { name: 'Screen', exact: true })).toBeChecked();
  await expect(page.getByText('Records everything visible on your primary display', { exact: false })).toBeVisible();
  expect(errors).toEqual([]);
});

for (const trigger of ['button', 'hotkey'] as const) {
  test(`first ${trigger} clip appears after saving finishes beyond the early refresh`, async ({ page }) => {
    const errors = await mockDesktop(page, { empty: true, captureDelay: 2500 });
    await expect(page.getByRole('button', { name: 'Save Clip', exact: true })).toBeVisible();
    // Establish a status poll with no saved clip before the first completion.
    await expect.poll(() => page.evaluate(() => window.__uiCalls.filter(call => call.command === 'get_recorder_status').length)).toBeGreaterThan(0);
    if (trigger === 'button') await page.getByRole('button', { name: 'Save Clip', exact: true }).click();
    else await page.evaluate(() => window.__TAURI_INTERNALS__.invoke('trigger_save_clip'));
    await expect(page.getByText('Saving clip...', { exact: true })).toBeVisible();
    await expect(page.getByRole('button', { name: 'Open New captured replay', exact: true })).toBeVisible({ timeout: 8000 });
    await expect(page.getByText('New clip captured!', { exact: true })).toBeVisible();
    expect(errors).toEqual([]);
  });
}
