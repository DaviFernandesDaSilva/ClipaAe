// Resolve the download buttons to the latest GitHub release installer.
// Falls back to the releases page (the href already in the HTML) on any failure.
(async () => {
  try {
    const response = await fetch(
      'https://api.github.com/repos/DaviFernandesDaSilva/ClipaAe/releases/latest',
      { headers: { Accept: 'application/vnd.github+json' } },
    );
    if (!response.ok) return;
    const release = await response.json();
    const asset = (release.assets || []).find((a) => a.name.endsWith('_x64-setup.exe'));
    if (!asset) return;

    for (const link of document.querySelectorAll('[data-download]')) {
      link.href = asset.browser_download_url;
    }

    const sizeMb = (asset.size / 1048576).toFixed(1).replace('.', ',');
    const label = `Versão atual: ${release.tag_name} · ${sizeMb} MB · Windows 10/11 64 bits`;
    for (const el of document.querySelectorAll('#release-info, [data-release-info]')) {
      el.textContent = label;
      el.hidden = false;
    }
  } catch {
    // Offline or rate-limited: keep the releases-page fallback links.
  }
})();
