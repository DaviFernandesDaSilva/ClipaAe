import { expect, test, type Page } from '@playwright/test';
import { clips, mockDesktop } from './fixtures';
import type { AudioClipMetadata } from '../src/types';

const DIAGNOSTIC_TEXT = 'ClipaAe detection diagnostic\n[recorder]\ncs2.exe in games: true\ndecision=exe_not_listed exe=cs2.exe\n';

async function stubClipboard(page: Page, fail: boolean) {
  await page.addInitScript((shouldFail) => {
    const clipboard = {
      writeText: async (text: string) => {
        if (shouldFail) throw new Error('Clipboard permission denied');
        (window as unknown as { __copiedText?: string }).__copiedText = text;
      },
    };
    Object.defineProperty(navigator, 'clipboard', { value: clipboard, configurable: true });
  }, fail);
}

async function openSupportDiagnostics(page: Page) {
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await page.getByRole('tab', { name: 'Support', exact: true }).click();
}

test('copy detection diagnostic puts the collected report on the clipboard', async ({ page }) => {
  await stubClipboard(page, false);
  const errors = await mockDesktop(page, { detectionDiagnostic: DIAGNOSTIC_TEXT });
  await openSupportDiagnostics(page);
  await page.getByRole('button', { name: 'Copy detection diagnostic' }).click();
  await expect(page.getByText('Detection diagnostic copied. Paste it in your report.')).toBeVisible();
  const copied = await page.evaluate(
    () => (window as unknown as { __copiedText?: string }).__copiedText,
  );
  expect(copied).toBe(DIAGNOSTIC_TEXT);
  const calls = await page.evaluate(
    () => window.__uiCalls.filter((call) => call.command === 'get_detection_diagnostic'),
  );
  expect(calls).toHaveLength(1);
  expect(errors).toEqual([]);
});

test('a failed collection shows a clear error instead of copying nothing', async ({ page }) => {
  await stubClipboard(page, false);
  await mockDesktop(page, { detectionDiagnosticError: true });
  await openSupportDiagnostics(page);
  await page.getByRole('button', { name: 'Copy detection diagnostic' }).click();
  await expect(
    page.getByText(/Could not collect the detection diagnostic:.*Recorder is not running/),
  ).toBeVisible();
  await expect(page.getByText('Detection diagnostic copied. Paste it in your report.')).toHaveCount(0);
  const copied = await page.evaluate(
    () => (window as unknown as { __copiedText?: string }).__copiedText,
  );
  expect(copied).toBeUndefined();
});

test('without clipboard access the report is shown for manual copying', async ({ page }) => {
  await stubClipboard(page, true);
  await mockDesktop(page, { detectionDiagnostic: DIAGNOSTIC_TEXT });
  await openSupportDiagnostics(page);
  await page.getByRole('button', { name: 'Copy detection diagnostic' }).click();
  await expect(
    page.getByText('Clipboard unavailable. Select the text below and copy it manually.'),
  ).toBeVisible();
  const manual = page.locator('textarea[readonly]');
  await expect(manual).toHaveValue(DIAGNOSTIC_TEXT);
  await expect(page.getByText('Detection diagnostic copied. Paste it in your report.')).toHaveCount(0);
});

const systemAudioMeta: AudioClipMetadata = {
  v: 1,
  target: 'monitor',
  audio_mode: 'Applications',
  chat_off_fullscreen: true,
  chat_off_source: 'base',
  primary_contains_chat: true,
  chat_containment: 'contained',
  tracks: [
    { i: 0, role: 'system', source_kind: 'loopback_device', source: 'default', suppressed: false, reason: null },
    { i: 1, role: 'chat', source_kind: 'none', source: '', suppressed: true, reason: 'chat_off_fullscreen_monitor' },
    { i: 2, role: 'microphone', source_kind: 'capture_device', source: 'default', suppressed: false, reason: null },
  ],
};

test('a monitor-capture clip labels track 0 System and warns about Discord', async ({ page }) => {
  const monitorClip = { ...clips[0], audio_meta: systemAudioMeta };
  const errors = await mockDesktop(page, { clips: [monitorClip, ...clips.slice(1)] });
  await page.getByRole('button', { name: 'Open Overtime winner', exact: true }).click();
  await expect(page.getByText('System audio', { exact: true })).toBeVisible();
  await expect(page.getByText('Game audio', { exact: true })).toHaveCount(0);
  await expect(
    page.getByText('In this capture, Discord is inside the System track. Setting Chat to 0% does not remove Discord from System.'),
  ).toBeVisible();
  expect(errors).toEqual([]);
});

test('a clip recorded with chat off in full screen disables the chat lane with the reason', async ({ page }) => {
  // systemAudioMeta records track 1 suppressed by
  // chat_off_fullscreen_monitor: the Chat lane must read as
  // disabled with the reason written, not as a silent track the
  // user should be able to turn up.
  const monitorClip = { ...clips[0], audio_meta: systemAudioMeta };
  const errors = await mockDesktop(page, { clips: [monitorClip, ...clips.slice(1)] });
  await page.getByRole('button', { name: 'Open Overtime winner', exact: true }).click();
  const chatRow = page.locator('.track-row.track-disabled');
  await expect(chatRow).toHaveCount(1);
  await expect(chatRow.getByText('OFF IN FULL SCREEN', { exact: true })).toBeVisible();
  await expect(chatRow.locator('.track-volume-slider')).toBeDisabled();
  await expect(chatRow.locator('.mute-toggle')).toBeDisabled();
  await expect(
    page.getByText('Chat was off in full screen in this recording, so the chat track has no audio to adjust.', { exact: false }),
  ).toBeVisible();
  // The other lanes stay adjustable.
  await expect(page.locator('.track-row:not(.track-disabled) .track-volume-slider').first()).toBeEnabled();
  expect(errors).toEqual([]);
});

test('a System clip with separate outputs does not claim Discord is inside System', async ({ page }) => {
  // Devices monitor capture with chat on another output: track 0 is
  // still System, but zeroing Chat does remove the Discord, so the
  // warning would be false and must stay off.
  const separateMeta: AudioClipMetadata = {
    ...systemAudioMeta,
    audio_mode: 'Devices',
    primary_contains_chat: false,
    chat_containment: 'separate',
    tracks: [
      { i: 0, role: 'system', source_kind: 'loopback_device', source: 'Headphones A', suppressed: false, reason: null },
      { i: 1, role: 'chat', source_kind: 'loopback_device', source: 'Headphones B', suppressed: false, reason: null },
      { i: 2, role: 'microphone', source_kind: 'capture_device', source: 'default', suppressed: false, reason: null },
    ],
  };
  const monitorClip = { ...clips[0], audio_meta: separateMeta };
  const errors = await mockDesktop(page, { clips: [monitorClip, ...clips.slice(1)] });
  await page.getByRole('button', { name: 'Open Overtime winner', exact: true }).click();
  await expect(page.getByText('System audio', { exact: true })).toBeVisible();
  await expect(page.locator('.system-track-warning')).toHaveCount(0);
  // Chat was recorded on this clip, so its lane stays adjustable.
  await expect(page.locator('.track-row.track-disabled')).toHaveCount(0);
  expect(errors).toEqual([]);
});

test('a legacy clip without audio metadata keeps the Game label and no warning', async ({ page }) => {
  const errors = await mockDesktop(page);
  await page.getByRole('button', { name: 'Open Overtime winner', exact: true }).click();
  await expect(page.getByText('Game audio', { exact: true })).toBeVisible();
  await expect(page.getByText('System audio', { exact: true })).toHaveCount(0);
  await expect(page.locator('.system-track-warning')).toHaveCount(0);
  expect(errors).toEqual([]);
});
