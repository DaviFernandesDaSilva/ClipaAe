import { test, expect, type Page } from '@playwright/test';
import { mockDesktop } from './fixtures';

const calls = (page: Page, command: string) =>
  page.evaluate(
    (command) => window.__uiCalls.filter((call) => call.command === command),
    command,
  );

test('library message stays dismissed after reopening the library and reloading', async ({ page }) => {
  await mockDesktop(page);
  const message = page.getByText(/Good games/);
  await expect(message).toBeVisible();
  await page.getByRole('button', { name: 'Dismiss library message' }).click();
  await expect(message).toHaveCount(0);
  await expect(page.getByText('Saved on this device')).toBeVisible();
  await page.getByRole('button', { name: 'Open Overtime winner', exact: true }).click();
  await page.getByRole('button', { name: 'All replays', exact: true }).click();
  await expect(message).toHaveCount(0);
  await page.reload();
  await expect(page.getByRole('heading', { name: 'Your replays.' })).toBeVisible();
  await expect(message).toHaveCount(0);
  await expect(page.getByRole('button', { name: 'Dismiss library message' })).toHaveCount(0);
});

test('interface text and images cannot be selected or dragged while fields remain editable', async ({ page }) => {
  await mockDesktop(page);
  const heading = page.getByRole('heading', { name: 'Your replays.' });
  const box = (await heading.boundingBox())!;
  await page.mouse.move(box.x + 2, box.y + box.height / 2);
  await page.mouse.down();
  await page.mouse.move(box.x + box.width - 2, box.y + box.height / 2, { steps: 12 });
  await page.mouse.up();
  expect(await page.evaluate(() => window.getSelection()?.toString())).toBe('');
  for (const selector of ['.brand-mark-img', '.clip-card img']) {
    expect(await page.locator(selector).first().evaluate(element =>
      element.dispatchEvent(new DragEvent('dragstart', { bubbles: true, cancelable: true })),
    )).toBe(false);
  }
  const search = page.getByRole('searchbox');
  await search.fill('Overtime');
  await search.selectText();
  expect(await search.evaluate(element => {
    const input = element as HTMLInputElement;
    return input.value.slice(input.selectionStart!, input.selectionEnd!);
  })).toBe('Overtime');
  await page.keyboard.type('Off the backboard');
  await expect(search).toHaveValue('Off the backboard');
  await expect(page.locator('.clip-card')).toHaveCount(1);
});

test('library search, game navigation, favorites and list actions remain usable', async ({
  page,
}, testInfo) => {
  const errors = await mockDesktop(page);
  await expect(
    page.getByRole('heading', { name: 'Your replays.' }),
  ).toBeVisible();
  await expect(page.locator('.clip-card')).toHaveCount(6);
  await page.screenshot({ path: testInfo.outputPath('library.png') });
  await page
    .getByRole('button', { name: 'Assetto Corsa', exact: true })
    .click();
  await expect(page.locator('.clip-card')).toHaveCount(3);
  await expect(
    page.getByRole('button', { name: 'Rocket League', exact: true }),
  ).toBeVisible();
  await page.getByRole('button', { name: 'All replays', exact: true }).click();
  await page.getByRole('button', { name: 'Favorites', exact: true }).click();
  await expect(page.locator('.clip-card')).toHaveCount(1);
  await page.getByRole('button', { name: 'All replays', exact: true }).click();
  await page.getByRole('searchbox').fill('nothing-matches');
  await expect(
    page.getByRole('heading', { name: 'No matching replays.' }),
  ).toBeVisible();
  await page
    .getByRole('button', { name: 'Clear filters', exact: true })
    .first()
    .click();
  await expect(page.locator('.clip-card')).toHaveCount(6);
  await page.getByRole('button', { name: 'List view', exact: true }).click();
  await expect(page.locator('.clip-row')).toHaveCount(6);
  await page
    .getByRole('button', { name: 'Favorite Off the backboard', exact: true })
    .click();
  await expect.poll(() => calls(page, 'toggle_favorite')).toHaveLength(1);
  await page
    .locator('.clip-row')
    .first()
    .getByRole('button', { name: 'Copy', exact: true })
    .click();
  await expect
    .poll(() => calls(page, 'copy_clip_to_clipboard'))
    .toHaveLength(1);
  expect((await calls(page, 'copy_clip_to_clipboard'))[0].args.id).toBe('1');
  await page
    .getByRole('button', { name: 'Delete Last second save', exact: true })
    .click();
  await expect(
    page.getByRole('button', { name: 'Delete?', exact: true }),
  ).toBeVisible();
  await page.getByRole('button', { name: 'Cancel deletion' }).click();
  expect(await calls(page, 'delete_clip')).toHaveLength(0);
  await page.screenshot({ path: testInfo.outputPath('library-list.png') });
  expect(errors).toEqual([]);
});

test('montage preserves chosen order and submits the reordered clips', async ({
  page,
}, testInfo) => {
  await mockDesktop(page);
  await page
    .getByRole('button', { name: 'Create montage', exact: true })
    .click();
  await page
    .getByRole('button', { name: 'Select Overtime winner', exact: true })
    .click();
  await page
    .getByRole('button', { name: 'Assetto Corsa', exact: true })
    .click();
  await page
    .getByRole('button', { name: 'Select The perfect line', exact: true })
    .click();
  await page.getByRole('button', { name: 'Continue with 2 clips' }).click();
  const dialog = page.getByRole('dialog');
  await expect(dialog).toBeVisible();
  await dialog
    .getByLabel('Montage title', { exact: true })
    .fill('Overtime highlights');
  await dialog
    .getByRole('button', { name: 'Move down', exact: true })
    .first()
    .click();
  await expect(dialog.locator('.montage-item-row').first()).toContainText(
    'The perfect line',
  );
  await page.screenshot({ path: testInfo.outputPath('montage.png') });
  await dialog
    .getByRole('button', { name: 'Create montage', exact: true })
    .click();
  await expect.poll(() => calls(page, 'build_montage_cmd')).toHaveLength(1);
  expect((await calls(page, 'build_montage_cmd'))[0].args).toMatchObject({
    ids: ['4', '1'],
    title: 'Overtime highlights',
  });
});

test('a failed montage build shows its error inside the modal', async ({ page }) => {
  await mockDesktop(page);
  await page.evaluate(() => {
    const original = window.__TAURI_INTERNALS__.invoke;
    window.__TAURI_INTERNALS__.invoke = (command, args) => command === 'build_montage_cmd'
      ? Promise.reject(new Error('Montage export failed: disk full')) : original(command, args);
  });
  await page.getByRole('button', { name: 'Create montage', exact: true }).click();
  await page.getByRole('button', { name: 'Select Overtime winner', exact: true }).click();
  await page.getByRole('button', { name: 'Select Off the backboard', exact: true }).click();
  await page.getByRole('button', { name: 'Continue with 2 clips' }).click();
  const dialog = page.getByRole('dialog');
  await dialog.getByRole('button', { name: 'Create montage', exact: true }).click();
  await expect(dialog.getByRole('alert')).toContainText('Montage export failed: disk full');
  await expect(dialog).toBeVisible();
  await expect(dialog.getByRole('button', { name: 'Create montage', exact: true })).toBeEnabled();
});

test('editor mixes audio, scrubs, trims and keeps export arguments intact', async ({
  page,
}, testInfo) => {
  const errors = await mockDesktop(page);
  await page
    .getByRole('button', { name: 'Open Overtime winner', exact: true })
    .click();
  await expect(page.locator('.editor-shell')).toBeVisible();
  await page
    .getByRole('button', { name: 'Mute Game audio', exact: true })
    .click();
  await page
    .getByRole('slider', { name: 'Chat audio volume', exact: true })
    .fill('0.5');
  await page.screenshot({ path: testInfo.outputPath('editor.png') });
  const lane = await page.locator('.video-lane .track-lane').boundingBox();
  await page.mouse.click(
    lane!.x + lane!.width * 0.25,
    lane!.y + lane!.height / 2,
  );
  await page.keyboard.press('i');
  await page.getByRole('button', { name: 'Save Trim', exact: true }).click();
  await expect.poll(() => calls(page, 'trim_clip_cmd')).toHaveLength(1);
  const trim = (await calls(page, 'trim_clip_cmd'))[0].args;
  expect(trim.id).toBe('1');
  expect(trim.startSecs).toBeGreaterThan(0);
  expect(trim.endSecs).toBeGreaterThan(trim.startSecs);
  expect(trim.mutedTracks).toEqual([true, false, false]);
  expect(trim.trackVolumes).toEqual([1, 0.5, 1]);
  await expect(
    page.getByRole('progressbar', { name: 'Export progress' }),
  ).toHaveCount(0);
  await page
    .getByRole('button', { name: '9:16 vertical', exact: true })
    .click();
  await expect(page.locator('.vertical-crop-window')).toBeVisible();
  await page.screenshot({ path: testInfo.outputPath('editor-vertical.png') });
  await page.getByRole('button', { name: 'Center Crop', exact: true }).click();
  await page
    .getByRole('button', { name: 'Export 9:16 MP4', exact: true })
    .click();
  await expect.poll(() => calls(page, 'export_vertical_cmd')).toHaveLength(1);
  expect((await calls(page, 'export_vertical_cmd'))[0].args.blurBg).toBe(false);
  expect(errors).toEqual([]);
});

test('share uses unsaved trim and audio mix and waits for export', async ({ page }) => {
  const errors = await mockDesktop(page, { shareDelay: 800 });
  await page.getByRole('button', { name: 'Open Overtime winner', exact: true }).click();
  await page.getByRole('button', { name: 'Mute Game audio', exact: true }).click();
  await page.getByRole('slider', { name: 'Chat audio volume', exact: true }).fill('0.5');
  const lane = await page.locator('.video-lane .track-lane').boundingBox();
  await page.mouse.click(lane!.x + lane!.width * 0.25, lane!.y + lane!.height / 2);
  await page.keyboard.press('i');
  await page.mouse.click(lane!.x + lane!.width * 0.75, lane!.y + lane!.height / 2);
  await page.keyboard.press('o');
  await page.getByRole('button', { name: 'Share Clip', exact: true }).click();
  await expect(page.getByRole('button', { name: 'Preparing share... 42%', exact: true })).toBeDisabled();
  await expect(page.getByRole('progressbar', { name: 'Export progress' })).toHaveAttribute('aria-valuenow', '42');
  await expect(page.getByRole('button', { name: 'Save Trim', exact: true })).toBeDisabled();
  await expect(page.getByRole('button', { name: 'On your Ctrl+V!', exact: true })).toBeVisible();
  const shares = await calls(page, 'copy_clip_to_clipboard');
  expect(shares).toHaveLength(1);
  expect(shares[0].args).toMatchObject({
    id: '1', mutedTracks: [true, false, false], trackVolumes: [1, 0.5, 1],
  });
  expect(shares[0].args.startSecs).toBeCloseTo(7.5, 0);
  expect(shares[0].args.endSecs).toBeCloseTo(22.5, 0);
  expect(await calls(page, 'trim_clip_cmd')).toHaveLength(0);
  expect(errors).toEqual([]);
});

test('failed share displays an error without claiming clipboard success', async ({ page }) => {
  await mockDesktop(page, { shareError: true });
  await page.getByRole('button', { name: 'Open Overtime winner', exact: true }).click();
  await page.getByRole('button', { name: 'Share Clip', exact: true }).click();
  await expect(page.locator('.toast.error')).toContainText('Share export failed');
  await expect(page.getByRole('button', { name: 'Share Clip', exact: true })).toBeEnabled();
  await expect(page.getByRole('button', { name: 'On your Ctrl+V!', exact: true })).toHaveCount(0);
});

test('failed clip details save never claims the details were saved', async ({ page }) => {
  await mockDesktop(page);
  await page.evaluate(() => {
    const original = window.__TAURI_INTERNALS__.invoke;
    window.__TAURI_INTERNALS__.invoke = (command, args) => command === 'update_clip_details'
      ? Promise.reject(new Error('Database is locked')) : original(command, args);
  });
  await page.getByRole('button', { name: 'Open Overtime winner', exact: true }).click();
  await page.getByLabel('Title', { exact: true }).fill('Renamed clip');
  await page.getByRole('button', { name: 'Save Details', exact: true }).click();
  await expect(page.locator('.toast.error')).toContainText('Database is locked');
  // The false "saved" check only lives for 1.6s, so sample it right
  // after the error lands instead of polling past its lifetime.
  await expect(page.getByRole('button', { name: 'Saved Details', exact: true })).toHaveCount(0, { timeout: 400 });
  await expect(page.getByRole('button', { name: 'Save Details', exact: true })).toBeVisible();
});

test('a config load failure explains itself and retry recovers Settings', async ({ page }) => {
  await mockDesktop(page, { configErrorOnce: true });
  const banner = page.locator('.config-error-banner');
  await expect(banner).toBeVisible();
  await expect(banner).toContainText('Config file is unreadable');
  // Without a config the UI stays in its pt-BR default.
  await page.getByRole('button', { name: 'Configurações', exact: true }).click();
  await expect(page.getByRole('dialog')).toHaveCount(0);
  await banner.getByRole('button', { name: 'Tentar de novo', exact: true }).click();
  await expect(banner).toHaveCount(0);
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await expect(page.getByRole('dialog')).toBeVisible();
});

test('a clips load failure shows an error state with retry, not the empty-library pitch', async ({ page }) => {
  await mockDesktop(page, { clipsErrorOnce: true });
  await expect(page.getByRole('heading', { name: 'Could not load your replays', exact: true })).toBeVisible();
  await expect(page.locator('.empty-state').getByText('Clips folder is unavailable')).toBeVisible();
  await expect(page.getByRole('heading', { name: 'Your next great play starts here.', exact: true })).toHaveCount(0);
  await page.evaluate(() => { (window as any).__clipsRecovered = true; });
  await page.getByRole('button', { name: 'Retry', exact: true }).click();
  await expect(page.locator('.clip-card')).toHaveCount(6);
});

test('settings trap focus, record shortcuts, autosave changes and restore focus', async ({
  page,
}, testInfo) => {
  await mockDesktop(page);
  const opener = page.getByRole('button', { name: 'Settings', exact: true });
  await opener.click();
  const dialog = page.getByRole('dialog');
  await expect(dialog).toBeVisible();
  await page.screenshot({ path: testInfo.outputPath('settings.png') });
  await dialog.getByRole('radio', { name: '45 FPS', exact: true }).check();
  await dialog.getByLabel('Save shortcut', { exact: true }).click();
  await page.keyboard.press('Escape');
  await expect(dialog).toBeVisible();
  await dialog.getByLabel('Save shortcut', { exact: true }).click();
  await page.keyboard.press('Control+Shift+K');
  await expect(
    dialog.getByLabel('Save shortcut', { exact: true }),
  ).toContainText('Ctrl+Shift+K');
  await expect(dialog.getByText('✓ Saved', { exact: true })).toBeVisible();
  await expect(dialog).toBeVisible();
  const saved = (await calls(page, 'save_config')).at(-1)!.args.cfg;
  expect(saved.fps).toBe(45);
  expect(saved.hotkey).toBe('Ctrl+Shift+K');
  await dialog.getByRole('button', { name: 'Close settings', exact: true }).focus();
  await page.keyboard.press('Shift+Tab');
  expect(
    await page.evaluate(() =>
      Boolean(document.activeElement?.closest('dialog')),
    ),
  ).toBe(true);
  await dialog.getByRole('button', { name: 'Close settings', exact: true }).click();
  await expect(dialog).not.toBeVisible();
  await expect(opener).toBeFocused();
  await opener.click();
  await page.keyboard.press('Escape');
  await expect(dialog).not.toBeVisible();
});

test('audio routing keeps device choices and accepts a generic application name', async ({ page }) => {
  await mockDesktop(page);
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  const dialog = page.getByRole('dialog');
  const clipPanel = dialog.locator('#settings-panel-clipping');
  await expect(clipPanel.getByText('Separate chat off: same output as Game', { exact: true })).toBeVisible();
  await clipPanel.getByLabel('Game audio', { exact: true }).selectOption('Headphones');
  await clipPanel.getByRole('button', { name: 'Use applications', exact: true }).click();
  await clipPanel.getByRole('button', { name: 'Choose application', exact: true }).click();
  await clipPanel.getByText('Enter executable name manually', { exact: true }).click();
  await expect(clipPanel.getByLabel('Chat application')).toBeVisible();
  await clipPanel.getByLabel('Chat application').fill('Some Chat App.exe');
  await expect(clipPanel.getByText('Some Chat App.exe is not running.', { exact: false })).toBeVisible();
  await clipPanel.getByLabel('Chat application').fill('Chat - voice channel');
  await expect(dialog.getByText('Fix audio settings to save', { exact: true })).toBeVisible();
  await dialog.getByRole('tab', { name: 'Appearance', exact: true }).click();
  await dialog.getByRole('button', { name: 'Review audio settings', exact: true }).click();
  await expect(dialog.getByRole('tab', { name: 'Clip', exact: true })).toHaveAttribute('aria-selected', 'true');
  await expect(dialog.getByRole('tab', { name: 'Clip', exact: true })).toBeFocused();
  await clipPanel.getByLabel('Chat application').fill('TeamSpeak.exe');
  await clipPanel.getByRole('button', { name: 'Use devices instead of applications', exact: true }).click();
  await expect(clipPanel.getByLabel('Game audio', { exact: true })).toHaveValue('Headphones');
  await clipPanel.getByRole('button', { name: 'Use applications', exact: true }).click();
  await clipPanel.getByRole('button', { name: 'Change', exact: true }).click();
  await clipPanel.getByText('Enter executable name manually', { exact: true }).click();
  await expect(clipPanel.getByLabel('Chat application')).toHaveValue('TeamSpeak.exe');
  await expect(dialog.getByText('✓ Saved', { exact: true })).toBeVisible();
  const saved = (await calls(page, 'save_config')).at(-1)!.args.cfg;
  expect(saved.audio_mode).toBe('Applications');
  expect(saved.chat_application).toBe('TeamSpeak.exe');
  expect(saved.audio_device).toBe('Headphones');
});

test('offline and first-run states still expose recorder controls', async ({
  page,
}, testInfo) => {
  await mockDesktop(page, { empty: true, offline: true, recorderDelay: 700 });
  await expect(
    page.getByRole('heading', { name: 'Your next great play starts here.' }),
  ).toBeVisible();
  await page.screenshot({ path: testInfo.outputPath('empty.png') });
  const toggle = page.locator('.recorder-toggle');
  const size = async () => {
    const box = (await toggle.boundingBox())!;
    return { width: box.width, height: box.height };
  };
  const initialSize = await size();
  await page
    .getByRole('button', { name: 'Start Clipper', exact: true })
    .click();
  await expect(toggle).toHaveText('Starting...');
  expect(await size()).toEqual(initialSize);
  await expect.poll(() => calls(page, 'start_recorder')).toHaveLength(1);
  await expect(
    page.getByText('No game detected', { exact: true }),
  ).toBeVisible();
  await expect(
    page.getByRole('button', { name: 'Add game', exact: true }),
  ).toBeVisible();
  expect(await size()).toEqual(initialSize);
  for (const theme of ['light', 'dark'] as const) {
    await page.emulateMedia({ colorScheme: theme });
    await expect(page.locator('html')).toHaveAttribute('data-theme', theme);
    const colors = await page.locator('.status-pill.no-game').evaluate(element => ({
      label: getComputedStyle(element).color,
      dot: getComputedStyle(element.querySelector('.status-dot')!).backgroundColor,
      offlineDot: 'rgb(157, 167, 174)',
    }));
    expect(colors.dot).not.toBe(colors.offlineDot);
    expect(colors.dot).toBe('rgb(217, 164, 65)');
    expect(colors.label).toBe('rgb(217, 164, 65)');
    await page.screenshot({ path: testInfo.outputPath(`recorder-ready-${theme}.png`) });
  }
  await page
    .getByRole('button', { name: 'Stop Clipper', exact: true })
    .click();
  await expect(toggle).toHaveText('Stopping...');
  expect(await size()).toEqual(initialSize);
  await expect(
    page.getByRole('button', { name: 'Start Clipper', exact: true }),
  ).toBeVisible();
  expect(await size()).toEqual(initialSize);
});

for (const size of [
  { width: 1020, height: 660 },
  { width: 480, height: 800 },
]) {
  test(`layout remains usable at ${size.width}x${size.height}`, async ({
    page,
  }, testInfo) => {
    await page.setViewportSize(size);
    await mockDesktop(page);
    await expect(
      page.getByRole('heading', { name: 'Your replays.' }),
    ).toBeVisible();
    expect(
      await page.evaluate(
        () => document.documentElement.scrollWidth <= innerWidth,
      ),
    ).toBe(true);
    await page.screenshot({ path: testInfo.outputPath('library-size.png') });
    await page
      .getByRole('button', { name: 'Open Overtime winner', exact: true })
      .click();
    await expect(
      page.getByRole('button', { name: 'Share Clip', exact: true }),
    ).toBeInViewport();
    await page.screenshot({ path: testInfo.outputPath('editor-size.png') });
    await page.getByRole('button', { name: 'Settings', exact: true }).click();
    await expect(page.getByRole('dialog')).toBeVisible();
    await expect(
      page.getByRole('tab', { name: 'Clip', exact: true }),
    ).toBeInViewport();
    await page.screenshot({ path: testInfo.outputPath('settings-size.png') });
  });
}

test('bulk delete removes the selected clips after confirmation', async ({
  page,
}) => {
  await mockDesktop(page);
  await page.getByRole('button', { name: 'Delete multiple', exact: true }).click();
  await page
    .getByRole('button', { name: 'Select Overtime winner', exact: true })
    .click();
  await page
    .getByRole('button', { name: 'Select The perfect line', exact: true })
    .click();
  await page.getByRole('button', { name: 'Delete 2' }).click();
  await expect(page.getByText('Delete 2 clips for good?')).toBeVisible();
  await page.getByRole('button', { name: 'Keep them' }).click();
  expect(await calls(page, 'delete_clip')).toHaveLength(0);
  await page.getByRole('button', { name: 'Delete 2' }).click();
  await page.getByRole('button', { name: 'Delete', exact: true }).click();
  await expect.poll(() => calls(page, 'delete_clip')).toHaveLength(2);
  await expect(page.getByText('Deleted 2 clips.')).toBeVisible();
  await expect(
    page.getByRole('button', { name: 'Open Overtime winner', exact: true }),
  ).toHaveCount(0);
  await expect(
    page.getByRole('button', { name: 'Delete multiple', exact: true }),
  ).toBeVisible();
});

test('select all picks every visible clip and Escape exits selection', async ({
  page,
}) => {
  await mockDesktop(page);
  await page.getByRole('button', { name: 'Delete multiple', exact: true }).click();
  await page.getByRole('button', { name: 'Select all' }).click();
  await expect(page.getByText('6 selected.')).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(
    page.getByRole('button', { name: 'Delete multiple', exact: true }),
  ).toBeVisible();
  expect(await calls(page, 'delete_clip')).toHaveLength(0);
});

test('new clips carry a badge that clears on click and after 20 minutes', async ({ page }) => {
  await page.clock.install();
  const errors = await mockDesktop(page, { unseen: 3 });
  await expect(page.locator('.new-clip-badge')).toHaveCount(3);
  await expect(page.locator('.nav-new-count')).toHaveText('3');
  await page.getByRole('button', { name: 'Open Overtime winner' }).click();
  await page.getByRole('button', { name: 'All replays' }).click();
  await expect(page.locator('.new-clip-badge')).toHaveCount(2);
  expect(await page.evaluate(() => window.__uiCalls.some((c) => c.command === 'mark_clip_seen' && c.args.id === '1'))).toBe(true);
  await page.clock.fastForward(21 * 60 * 1000);
  await expect(page.locator('.new-clip-badge')).toHaveCount(0);
  await expect(page.locator('.nav-new-count')).toHaveCount(0);
  expect(errors).toEqual([]);
});
