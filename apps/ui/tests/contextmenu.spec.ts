import { test, expect, type Locator } from '@playwright/test';
import { mockDesktop } from './fixtures';

// dispatchEvent returns false when any listener called preventDefault(),
// which is exactly what keeps the WebView2 browser menu from opening.
const dispatchContextMenu = (locator: Locator) =>
  locator.evaluate((element) =>
    element.dispatchEvent(
      new MouseEvent('contextmenu', { bubbles: true, cancelable: true }),
    ),
  );

test('right-click on empty app area never opens the native browser menu', async ({ page }) => {
  await mockDesktop(page);
  await expect(page.getByRole('heading', { name: 'Your replays.' })).toBeVisible();
  // Empty area (page heading) and a clip card both block the native menu.
  expect(await dispatchContextMenu(page.getByRole('heading', { name: 'Your replays.' }))).toBe(false);
  expect(await dispatchContextMenu(page.locator('.clip-card').first())).toBe(false);
});

test('an app context-menu handler still runs and is not overridden by the guard', async ({ page }) => {
  await mockDesktop(page);
  const card = page.locator('.clip-card').first();
  await expect(card).toBeVisible();
  // Synthetic stand-in for a custom app menu: it marks the event as handled
  // and "opens" by flagging the element. The guard must let it run.
  await card.evaluate((element) => {
    element.addEventListener('contextmenu', (event) => {
      event.preventDefault();
      element.setAttribute('data-custom-menu', 'open');
    });
  });
  expect(await dispatchContextMenu(card)).toBe(false);
  await expect(card).toHaveAttribute('data-custom-menu', 'open');
});

test('right-click inside text fields keeps the native menu for copy and paste', async ({ page }) => {
  await mockDesktop(page);
  const search = page.getByRole('searchbox');
  await expect(search).toBeVisible();
  expect(await dispatchContextMenu(search)).toBe(true);
  // contentEditable regions keep the native menu too.
  const editableKeptNativeMenu = await page.evaluate(() => {
    const editor = document.createElement('div');
    editor.contentEditable = 'true';
    editor.textContent = 'editable';
    document.body.append(editor);
    const notPrevented = editor.dispatchEvent(
      new MouseEvent('contextmenu', { bubbles: true, cancelable: true }),
    );
    editor.remove();
    return notPrevented;
  });
  expect(editableKeptNativeMenu).toBe(true);
});
