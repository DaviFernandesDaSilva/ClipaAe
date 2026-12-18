// The WebView2 host shows the browser context menu (Back / Reload /
// Save as / Print / Inspect...) on right-click. ClipaAe is a desktop app,
// so that menu must never appear. This guard blocks the native menu
// everywhere except inside text fields, where copy/paste stays useful.
//
// The listener sits on `document` in the bubble phase, so app handlers
// (React attaches at the root container) always run first: a custom menu
// that calls preventDefault() or stopPropagation() is never overridden.
export function disableNativeContextMenu(): void {
  document.addEventListener('contextmenu', (event) => {
    if (event.defaultPrevented) return;
    const target = event.target;
    if (target instanceof Element) {
      const editable =
        target.closest('input, textarea') !== null ||
        (target instanceof HTMLElement && target.isContentEditable);
      if (editable) return;
    }
    event.preventDefault();
  });
}
