import { test, expect } from '@playwright/test';
import { mockDesktop } from './fixtures';

const perf = {
  buffer_bytes: 165_000_000,
  buffer_max_bytes: 536_870_912,
  buffer_secs_held: 28,
  encoder_name: 'NVENC (placa NVIDIA)',
  measured_bitrate_bps: 29_800_000,
  dropped_frames: 0,
  process_memory_bytes: 174_000_000,
  out_width: 1920,
  out_height: 1080,
};

test('performance tab shows live recorder numbers', async ({ page }) => {
  await mockDesktop(page, { perf });
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await page.getByRole('tab', { name: 'Performance', exact: true }).click();
  await expect(page.getByText(/166 MB \(app ~8\.6 MB/)).toBeVisible();
  await expect(page.getByText(/157 MB \/ 512 MB/)).toBeVisible();
  await expect(page.getByText(/NVENC/)).toBeVisible();
  await expect(page.getByText(/29\.8 Mbps/)).toBeVisible();
  await expect(page.getByText(/Dropped frames/)).toBeVisible();
});

test('without perf it shows estimates and the offline notice, no fake zeros', async ({ page }) => {
  await mockDesktop(page, { perf: null });
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await page.getByRole('tab', { name: 'Performance', exact: true }).click();
  await expect(page.getByText(/live numbers/i)).toBeVisible();
  // Fixture config: 30 s buffer, balanced, 1080p60 -> 20 Mbps -> ~71.5 MiB.
  await expect(page.locator('#settings-panel-performance').getByText(/~71\.5 MB/)).toBeVisible();
  await expect(page.getByText(/^0 MB$/)).toHaveCount(0);
});

test('estimates react to the draft quality', async ({ page }) => {
  await mockDesktop(page, { perf: null });
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await page.getByRole('radio', { name: /Economy/ }).check();
  await page.getByRole('tab', { name: 'Performance', exact: true }).click();
  // Economy 1080p60 = 12 Mbps -> 30 s clip ~42.9 MiB.
  await expect(page.locator('#settings-panel-performance').getByText(/~42\.9 MB/)).toBeVisible();
});
