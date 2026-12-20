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

test('an error toast stays readable past the short toast lifetime and can be dismissed', async ({ page }) => {
  await mockDesktop(page, { shareError: true });
  await page.getByRole('button', { name: 'Open Overtime winner', exact: true }).click();
  await page.getByRole('button', { name: 'Share Clip', exact: true }).click();
  const toast = page.locator('.toast.error');
  await expect(toast).toContainText('Share export failed');
  // Ordinary toasts expire at 3.2s; an error the user may need to
  // act on must still be there after that.
  await page.waitForTimeout(3_600);
  await expect(toast).toBeVisible();
  await toast.getByRole('button', { name: 'Close', exact: true }).click();
  await expect(toast).toHaveCount(0);
});
