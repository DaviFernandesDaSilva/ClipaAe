import { test, expect, type Page } from '@playwright/test';
import { mockDesktop } from './fixtures';

const calls = (page: Page, command: string) =>
  page.evaluate(
    (command) => window.__uiCalls.filter((call) => call.command === command),
    command,
  );

const savedConfig = async (page: Page) => (await calls(page, 'save_config')).at(-1)?.args.cfg;

const ICON = 'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8Xw8AAwMCAO+ip1sAAAAASUVORK5CYII=';

const windowedApps = [
  { exe: 'RocketLeague.exe', title: 'Rocket League', memory_mb: 1400, fullscreen: true, big: true, icon: ICON },
  { exe: 'Discord.exe', title: 'Discord', memory_mb: 400, fullscreen: false, big: true, icon: ICON },
  { exe: 'notepad.exe', title: 'Untitled - Notepad', memory_mb: 12, fullscreen: false, big: false, icon: null },
];

async function openAudioSettings(page: Page) {
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  const dialog = page.getByRole('dialog');
  return dialog.locator('#settings-panel-clipping');
}

test('audio section shows the three tracks with plain-language help', async ({ page }) => {
  await mockDesktop(page, {
    config: { audio_mode: 'Applications' },
    captureApplications: windowedApps,
    audioApplications: ['Discord.exe', 'RocketLeague.exe'],
  });
  const clipPanel = await openAudioSettings(page);
  await expect(clipPanel.getByText('Each sound goes to its own track. In the editor you adjust the volume of each one.', { exact: true })).toBeVisible();
  await expect(clipPanel.getByText('Game sound', { exact: true })).toBeVisible();
  await expect(clipPanel.getByText('Follows the game you are recording', { exact: true })).toBeVisible();
  await expect(clipPanel.getByText('Voice chat', { exact: true })).toBeVisible();
  await expect(clipPanel.getByText('No application chosen yet', { exact: true })).toBeVisible();
  await expect(clipPanel.getByText('Microphone', { exact: true }).first()).toBeVisible();
  await expect(clipPanel.getByRole('button', { name: 'Game sound', exact: true })).toHaveAttribute('aria-pressed', 'true');
  await expect(clipPanel.getByRole('button', { name: 'Voice chat', exact: true })).toHaveAttribute('aria-pressed', 'false');
});

test('chat picker lists only open chat apps with icons and saves the chosen executable', async ({ page }) => {
  await mockDesktop(page, {
    config: { audio_mode: 'Applications' },
    captureApplications: windowedApps,
    audioApplications: ['Discord.exe', 'RocketLeague.exe', 'notepad.exe', 'Mumble.exe'],
  });
  const clipPanel = await openAudioSettings(page);
  await clipPanel.getByRole('button', { name: 'Choose application', exact: true }).click();
  const items = clipPanel.locator('.chat-picker .running-games li');
  // Only allowlisted chat/voice apps that are open: Discord (windowed)
  // and Mumble (process list). Games and editors never appear.
  await expect(items).toHaveCount(2);
  await expect(items.nth(0)).toContainText('Discord');
  await expect(items.nth(0).locator('img')).toBeVisible();
  await expect(items.nth(1)).toContainText('Mumble');
  await expect(clipPanel.locator('.chat-picker')).not.toContainText('Rocket League');
  await expect(clipPanel.locator('.chat-picker')).not.toContainText('Notepad');

  await clipPanel.getByRole('button', { name: 'Use Discord for voice chat', exact: true }).click();
  await expect(clipPanel.getByText('open now', { exact: true })).toBeVisible();
  await expect(clipPanel.getByRole('button', { name: 'Voice chat', exact: true })).toHaveAttribute('aria-pressed', 'true');
  await expect.poll(async () => (await savedConfig(page))?.chat_application).toBe('Discord.exe');
  const saved = await savedConfig(page);
  expect(saved.audio_mode).toBe('Applications');
});

test('chat picker shows the empty state when no chat app is open', async ({ page }) => {
  await mockDesktop(page, {
    config: { audio_mode: 'Applications' },
    captureApplications: [
      { exe: 'brave.exe', title: 'Brave', memory_mb: 900, fullscreen: false, big: true, icon: ICON },
      { exe: 'Code.exe', title: 'Visual Studio Code', memory_mb: 800, fullscreen: false, big: true, icon: ICON },
    ],
    audioApplications: ['brave.exe', 'Code.exe'],
  });
  const clipPanel = await openAudioSettings(page);
  await clipPanel.getByRole('button', { name: 'Choose application', exact: true }).click();
  await expect(clipPanel.locator('.chat-picker .running-games li')).toHaveCount(0);
  await expect(clipPanel.getByText('No chat app is open. Open Discord (or another voice app) and hit Refresh.', { exact: true })).toBeVisible();
  // Escape routes stay available.
  await expect(clipPanel.getByRole('button', { name: 'Browse .exe file', exact: true })).toBeVisible();
});

test('chat picker search narrows the list', async ({ page }) => {
  await mockDesktop(page, {
    config: { audio_mode: 'Applications' },
    captureApplications: windowedApps,
    audioApplications: ['Discord.exe', 'RocketLeague.exe'],
  });
  const clipPanel = await openAudioSettings(page);
  await clipPanel.getByRole('button', { name: 'Choose application', exact: true }).click();
  await clipPanel.getByLabel('Search running applications').fill('disc');
  const items = clipPanel.locator('.chat-picker .running-games li');
  await expect(items).toHaveCount(1);
  await expect(items.nth(0)).toContainText('Discord');
});

test('a tray chat app without a window still appears in the picker', async ({ page }) => {
  await mockDesktop(page, {
    config: { audio_mode: 'Applications' },
    captureApplications: [windowedApps[0]],
    audioApplications: ['Discord.exe', 'RocketLeague.exe'],
  });
  const clipPanel = await openAudioSettings(page);
  await clipPanel.getByRole('button', { name: 'Choose application', exact: true }).click();
  await expect(clipPanel.getByRole('button', { name: 'Use Discord for voice chat', exact: true })).toBeVisible();
  await clipPanel.getByRole('button', { name: 'Use Discord for voice chat', exact: true }).click();
  await expect.poll(async () => (await savedConfig(page))?.chat_application).toBe('Discord.exe');
});

test('a chosen chat app that is not running shows the not-open state', async ({ page }) => {
  await mockDesktop(page, {
    config: { audio_mode: 'Applications', chat_application: 'Mumble.exe' },
    captureApplications: windowedApps,
    audioApplications: ['Discord.exe', 'RocketLeague.exe'],
  });
  const clipPanel = await openAudioSettings(page);
  await expect(clipPanel.getByText('Mumble', { exact: true })).toBeVisible();
  await expect(clipPanel.getByText('not open', { exact: true })).toBeVisible();
  await expect(clipPanel.getByText('Mumble.exe is not running.', { exact: false })).toBeVisible();
  await expect(clipPanel.getByRole('button', { name: 'Change', exact: true })).toBeVisible();
});

test('track toggles switch game, chat and microphone off and back on', async ({ page }) => {
  await mockDesktop(page, {
    config: { audio_mode: 'Applications', chat_application: 'Discord.exe' },
    captureApplications: windowedApps,
    audioApplications: ['Discord.exe', 'RocketLeague.exe'],
  });
  const clipPanel = await openAudioSettings(page);
  await clipPanel.getByRole('button', { name: 'Game sound', exact: true }).click();
  await expect.poll(async () => (await savedConfig(page))?.game_audio_enabled).toBe(false);

  await clipPanel.getByRole('button', { name: 'Voice chat', exact: true }).click();
  await expect.poll(async () => (await savedConfig(page))?.chat_application).toBeNull();
  await expect(clipPanel.getByText('No application chosen yet', { exact: true })).toBeVisible();
  await clipPanel.getByRole('button', { name: 'Voice chat', exact: true }).click();
  await expect.poll(async () => (await savedConfig(page))?.chat_application).toBe('Discord.exe');

  await clipPanel.getByRole('button', { name: 'Microphone', exact: true }).click();
  await expect.poll(async () => (await savedConfig(page))?.mic_device).toBe('off');
  await clipPanel.getByRole('button', { name: 'Microphone', exact: true }).click();
  await expect.poll(async () => (await savedConfig(page))?.mic_device).toBe('default');
});

test('screen capture names the caution state instead of dropping chat silently', async ({ page }) => {
  // Monitor capture without a known game: containment is unknown
  // and the separate chat track is off by caution. The settings
  // must say so and name the way out, not just show the toggle.
  await mockDesktop(page, {
    config: { mode: 'ScreenCapture', audio_mode: 'Applications', chat_application: 'Discord.exe' },
    captureApplications: windowedApps,
    audioApplications: ['Discord.exe', 'RocketLeague.exe'],
  });
  const clipPanel = await openAudioSettings(page);
  await expect(
    clipPanel.getByText('Separate chat off by caution: with no known game open', { exact: false }),
  ).toBeVisible();
  await expect(
    clipPanel.getByText('To separate it, capture the game window or route chat to the default output.', { exact: false }),
  ).toBeVisible();

  // The chat card itself reads as off in full screen: dimmed header,
  // a badge in the state line, and a note naming the way out.
  const chatCard = clipPanel.locator('.audio-track', { hasText: 'Voice chat' });
  await expect(chatCard).toHaveClass(/dimmed/);
  await expect(chatCard.getByText('Off in full screen', { exact: true })).toBeVisible();
  await expect(
    clipPanel.getByText('Chat is off in full screen: full-screen clips are saved without the separate chat track.', { exact: false }),
  ).toBeVisible();

  // Turning the caution toggle off keeps the chat track and clears
  // the caution state, the badge and the dimming.
  await clipPanel.getByRole('button', { name: 'Do not record chat twice', exact: true }).click();
  await expect(
    clipPanel.getByText('Separate chat off by caution', { exact: false }),
  ).toHaveCount(0);
  await expect(chatCard.getByText('Off in full screen', { exact: true })).toHaveCount(0);
  await expect(chatCard).not.toHaveClass(/dimmed/);
});

test('devices mode shows the do-not-record-chat-twice toggle and saves it', async ({ page }) => {
  await mockDesktop(page, {
    config: { audio_mode: 'Devices' },
    captureApplications: windowedApps,
    audioApplications: ['Discord.exe'],
  });
  const clipPanel = await openAudioSettings(page);
  const toggle = clipPanel.getByRole('button', { name: 'Do not record chat twice', exact: true });
  await expect(toggle).toBeVisible();
  // The help must admit the toggle is inert on the same output.
  await expect(
    clipPanel.getByText('On the same output, turning this off does not separate chat', { exact: false }),
  ).toBeVisible();
  await expect(toggle).toHaveAttribute('aria-pressed', 'true');
  await toggle.click();
  await expect.poll(async () => (await savedConfig(page))?.chat_off_fullscreen).toBe(false);
  await toggle.click();
  await expect.poll(async () => (await savedConfig(page))?.chat_off_fullscreen).toBe(true);
});

test('devices mode with a single output shows the separate chat as off', async ({ page }) => {
  // The fixture has one output (Headphones, default) and the saved
  // config routes both the game and the chat to it, so the separate
  // chat track cannot exist: the track state must say so plainly.
  await mockDesktop(page, {
    config: { audio_mode: 'Devices' },
    captureApplications: windowedApps,
    audioApplications: ['Discord.exe'],
  });
  const clipPanel = await openAudioSettings(page);
  await expect(clipPanel.getByText('Separate chat off: same output as Game', { exact: true })).toBeVisible();
  await expect(clipPanel.getByText('Chat already plays through that output, so it is recorded in the first track.', { exact: false })).toBeVisible();

  // Turning the chat device off clears the same-output state.
  await clipPanel.getByLabel('Chat audio', { exact: true }).selectOption('off');
  await expect(clipPanel.getByText('Separate chat off: same output as Game', { exact: true })).toHaveCount(0);
});

test('microphone gain slider saves, resets on double click and disables with the mic off', async ({ page }) => {
  await mockDesktop(page, {
    config: { audio_mode: 'Applications' },
    captureApplications: windowedApps,
    audioApplications: ['Discord.exe', 'RocketLeague.exe'],
  });
  const clipPanel = await openAudioSettings(page);
  const gain = clipPanel.getByRole('slider', { name: 'Microphone gain', exact: true });
  await expect(gain).toHaveValue('100');
  await expect(clipPanel.getByText('100%', { exact: true })).toBeVisible();
  await expect(clipPanel.getByText('The new gain applies to the next recording or clip. The meter shows the level during a long recording. For clips already recorded, adjust the Microphone track in the editor.', { exact: true })).toBeVisible();

  await gain.fill('150');
  await expect(clipPanel.getByText('150%', { exact: true })).toBeVisible();
  await expect.poll(async () => (await savedConfig(page))?.mic_gain_percent).toBe(150);

  await gain.dblclick();
  await expect(gain).toHaveValue('100');
  await expect.poll(async () => (await savedConfig(page))?.mic_gain_percent).toBe(100);

  await clipPanel.getByRole('button', { name: 'Microphone', exact: true }).click();
  await expect(gain).toBeDisabled();
  await clipPanel.getByRole('button', { name: 'Microphone', exact: true }).click();
  await expect(gain).toBeEnabled();
});

test('microphone gain in the recording profile saves as an override', async ({ page }) => {
  await mockDesktop(page, {
    config: { audio_mode: 'Applications', mic_gain_percent: 120 },
    captureApplications: windowedApps,
    audioApplications: ['Discord.exe', 'RocketLeague.exe'],
  });
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  const dialog = page.getByRole('dialog');
  await dialog.getByRole('tab', { name: 'Recording', exact: true }).click();
  const recPanel = dialog.locator('#settings-panel-recording');
  const gain = recPanel.getByRole('slider', { name: 'Microphone gain', exact: true });
  // Inherits the clip value until changed here.
  await expect(gain).toHaveValue('120');
  await gain.fill('175');
  await expect.poll(async () => (await savedConfig(page))?.recording?.mic_gain_percent).toBe(175);
  expect((await savedConfig(page))?.mic_gain_percent).toBe(120);
});

test('device mode stays reachable through the advanced link', async ({ page }) => {
  await mockDesktop(page, {
    config: { audio_mode: 'Applications' },
    captureApplications: windowedApps,
    audioApplications: ['Discord.exe'],
  });
  const clipPanel = await openAudioSettings(page);
  await clipPanel.getByRole('button', { name: 'Use devices instead of applications', exact: true }).click();
  await expect(clipPanel.getByLabel('Game audio', { exact: true })).toBeVisible();
  await expect(clipPanel.getByLabel('Chat audio', { exact: true })).toBeVisible();
  await expect.poll(async () => (await savedConfig(page))?.audio_mode).toBe('Devices');
  await clipPanel.getByRole('button', { name: 'Use applications', exact: true }).click();
  await expect(clipPanel.getByRole('button', { name: 'Choose application', exact: true })).toBeVisible();
  await expect.poll(async () => (await savedConfig(page))?.audio_mode).toBe('Applications');
});
