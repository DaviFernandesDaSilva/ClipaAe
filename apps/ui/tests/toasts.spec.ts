import { test, expect } from '@playwright/test';
import { mockDesktop } from './fixtures';

test('a toggling status error does not stack identical toasts', async ({ page }) => {
  const message = 'Could not register the Save Clip hotkey Shift+F10: HotKey already registered.';
  await mockDesktop(page, { flipStatusError: message });
  const toasts = page.locator('.toast-stack .toast', { hasText: 'Shift+F10' });
  // The first appearance proves the error surfaced once.
  await expect(toasts.first()).toBeVisible({ timeout: 10_000 });
  // Across several poll cycles the error flips off/on; never more than one
  // identical toast at a time, and no fresh one within the dedupe window.
  for (let i = 0; i < 6; i++) {
    await page.waitForTimeout(1_000);
    expect(await toasts.count()).toBeLessThanOrEqual(1);
  }
});
