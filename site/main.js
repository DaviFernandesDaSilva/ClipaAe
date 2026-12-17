// Scroll-reveal animations, count-up stats, screenshot tilt and nav shadow.
(() => {
  const reduced = window.matchMedia('(prefers-reduced-motion: reduce)').matches;

  const revealObserver = new IntersectionObserver(
    (entries) => {
      for (const entry of entries) {
        if (entry.isIntersecting) {
          entry.target.classList.add('visible');
          revealObserver.unobserve(entry.target);
        }
      }
    },
    { threshold: 0.12, rootMargin: '0px 0px -40px 0px' },
  );
  for (const el of document.querySelectorAll('.reveal')) revealObserver.observe(el);

  const countObserver = new IntersectionObserver(
    (entries) => {
      for (const entry of entries) {
        if (!entry.isIntersecting) continue;
        countObserver.unobserve(entry.target);
        const el = entry.target;
        const target = Number(el.dataset.count);
        const prefix = el.dataset.prefix || '';
        const suffix = el.dataset.suffix || '';
        if (reduced || !Number.isFinite(target)) {
          el.textContent = `${prefix}${target}${suffix}`;
          continue;
        }
        const duration = 1100;
        const start = performance.now();
        const tick = (now) => {
          const progress = Math.min((now - start) / duration, 1);
          const eased = 1 - Math.pow(1 - progress, 3);
          el.textContent = `${prefix}${Math.round(target * eased)}${suffix}`;
          if (progress < 1) requestAnimationFrame(tick);
        };
        requestAnimationFrame(tick);
      }
    },
    { threshold: 0.4 },
  );
  for (const el of document.querySelectorAll('[data-count]')) countObserver.observe(el);

  if (!reduced && window.matchMedia('(hover: hover)').matches) {
    for (const el of document.querySelectorAll('.tilt')) {
      el.addEventListener('mousemove', (event) => {
        const rect = el.getBoundingClientRect();
        const x = (event.clientX - rect.left) / rect.width - 0.5;
        const y = (event.clientY - rect.top) / rect.height - 0.5;
        el.style.transform = `perspective(1100px) rotateX(${(-y * 4).toFixed(2)}deg) rotateY(${(x * 5).toFixed(2)}deg) translateY(-3px)`;
      });
      el.addEventListener('mouseleave', () => {
        el.style.transform = '';
      });
    }
  }

  const nav = document.querySelector('.nav');
  const onScroll = () => nav.classList.toggle('scrolled', window.scrollY > 12);
  window.addEventListener('scroll', onScroll, { passive: true });
  onScroll();
})();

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
