// Scroll-reveal animations, count-up stats, screenshot tilt and nav shadow.
(() => {
  const reduced = window.matchMedia('(prefers-reduced-motion: reduce)').matches;

  const revealObserver = new IntersectionObserver(
    (entries) => {
      for (const entry of entries) {
        // Reveal when entering the viewport or already scrolled past (fast jumps).
        if (entry.isIntersecting || entry.boundingClientRect.bottom < 0) {
          entry.target.classList.add('visible');
          revealObserver.unobserve(entry.target);
        }
      }
    },
    { threshold: 0, rootMargin: '0px 0px -8% 0px' },
  );
  for (const el of document.querySelectorAll('.reveal')) revealObserver.observe(el);

  // Fallback: fast scroll jumps can skip IntersectionObserver thresholds.
  const revealSweep = () => {
    for (const el of document.querySelectorAll('.reveal:not(.visible)')) {
      if (el.getBoundingClientRect().top < innerHeight * 0.92) {
        el.classList.add('visible');
        revealObserver.unobserve(el);
      }
    }
  };
  window.addEventListener('scroll', revealSweep, { passive: true });
  revealSweep();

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

  if (window.matchMedia('(hover: hover)').matches) {
    for (const el of document.querySelectorAll('.tilt')) {
      el.addEventListener('mouseenter', () => el.classList.add('tilting'));
      el.addEventListener('mousemove', (event) => {
        const rect = el.getBoundingClientRect();
        const x = (event.clientX - rect.left) / rect.width - 0.5;
        const y = (event.clientY - rect.top) / rect.height - 0.5;
        el.style.transform = `perspective(900px) rotateX(${(-y * 13).toFixed(2)}deg) rotateY(${(x * 16).toFixed(2)}deg) scale(1.03) translateY(-4px)`;
        el.style.setProperty('--gx', `${(x + 0.5) * 100}%`);
        el.style.setProperty('--gy', `${(y + 0.5) * 100}%`);
      });
      el.addEventListener('mouseleave', () => {
        el.classList.remove('tilting');
        el.style.transform = '';
      });
    }

    // Ambient glow trailing the cursor.
    const glow = document.querySelector('.cursor-glow');
    if (glow) {
      let gx = innerWidth / 2;
      let gy = innerHeight / 3;
      let tx = gx;
      let ty = gy;
      window.addEventListener('mousemove', (event) => {
        tx = event.clientX;
        ty = event.clientY;
      }, { passive: true });
      const followGlow = () => {
        gx += (tx - gx) * 0.08;
        gy += (ty - gy) * 0.08;
        glow.style.left = `${gx}px`;
        glow.style.top = `${gy}px`;
        requestAnimationFrame(followGlow);
      };
      requestAnimationFrame(followGlow);
    }
  }

  // Marquee driven by JS: speeds up with scroll velocity.
  const marqueeTrack = document.querySelector('.marquee-track');
  if (marqueeTrack) {
    marqueeTrack.style.animation = 'none';
    let pos = 0;
    let velocity = 0;
    let lastY = window.scrollY;
    let hovering = false;
    marqueeTrack.parentElement.addEventListener('mouseenter', () => { hovering = true; });
    marqueeTrack.parentElement.addEventListener('mouseleave', () => { hovering = false; });
    const marqueeStep = () => {
      const dy = window.scrollY - lastY;
      lastY = window.scrollY;
      velocity = velocity * 0.92 + Math.abs(dy) * 0.35;
      if (!hovering) pos -= 0.55 + Math.min(velocity, 14);
      const half = marqueeTrack.scrollWidth / 2;
      if (half > 0 && -pos >= half) pos += half;
      marqueeTrack.style.transform = `translateX(${pos}px)`;
      requestAnimationFrame(marqueeStep);
    };
    requestAnimationFrame(marqueeStep);
  }

  const nav = document.querySelector('.nav');
  const onScroll = () => nav.classList.toggle('scrolled', window.scrollY > 12);
  window.addEventListener('scroll', onScroll, { passive: true });
  onScroll();

  // Word-by-word reveal on section titles.
  for (const title of document.querySelectorAll('main h2')) {
    if (!title.closest('.reveal')) {
      title.classList.add('reveal');
      revealObserver.observe(title);
    }
    const words = title.textContent.trim().split(/\s+/);
    title.textContent = '';
    words.forEach((word, i) => {
      const span = document.createElement('span');
      span.className = 'word';
      span.style.setProperty('--wi', i);
      span.textContent = word;
      title.append(span, document.createTextNode(' '));
    });
  }

  // Spotlight glow following the mouse on cards.
  if (!reduced && window.matchMedia('(hover: hover)').matches) {
    for (const card of document.querySelectorAll('.stat-row li, .rust-grid article, .steps-grid li')) {
      card.addEventListener('mousemove', (event) => {
        const rect = card.getBoundingClientRect();
        card.style.setProperty('--mx', `${event.clientX - rect.left}px`);
        card.style.setProperty('--my', `${event.clientY - rect.top}px`);
      });
    }
    // Magnetic primary buttons.
    for (const btn of document.querySelectorAll('.btn-primary')) {
      btn.addEventListener('mousemove', (event) => {
        const rect = btn.getBoundingClientRect();
        const x = event.clientX - rect.left - rect.width / 2;
        const y = event.clientY - rect.top - rect.height / 2;
        btn.style.transform = `translate(${x * 0.12}px, ${y * 0.18 - 2}px)`;
      });
      btn.addEventListener('mouseleave', () => {
        btn.style.transform = '';
      });
    }
  }

  // Scroll progress bar + scroll-linked hero and image parallax.
  const progress = document.querySelector('.scroll-progress');
  const heroShot = document.querySelector('.shot-hero');
  if (heroShot) {
    heroShot.addEventListener('animationend', () => heroShot.classList.remove('hero-anim'), { once: true });
  }
  const parallaxImgs = [...document.querySelectorAll('.feature .shot img')];
  let ticking = false;
  const onScrollFx = () => {
    if (ticking) return;
    ticking = true;
    requestAnimationFrame(() => {
      ticking = false;
      const max = document.documentElement.scrollHeight - innerHeight;
      progress.style.width = `${max > 0 ? (scrollY / max) * 100 : 0}%`;
      if (reduced) return;
      if (heroShot) {
        const p = Math.min(scrollY / 700, 1);
        heroShot.style.transform = `scale(${1 - p * 0.04}) translateY(${p * 26}px)`;
        heroShot.style.opacity = `${1 - p * 0.25}`;
      }
      for (const img of parallaxImgs) {
        const rect = img.parentElement.getBoundingClientRect();
        if (rect.bottom < 0 || rect.top > innerHeight) continue;
        const p = (rect.top + rect.height / 2 - innerHeight / 2) / innerHeight;
        img.style.transform = `scale(1.07) translateY(${(-p * 14).toFixed(1)}px)`;
      }
    });
  };
  window.addEventListener('scroll', onScrollFx, { passive: true });
  onScrollFx();

  // Hero particle network (Vanta-style), paused offscreen.
  const canvas = document.querySelector('.hero-canvas');
  if (canvas && !reduced) {
    const ctx = canvas.getContext('2d');
    const mouse = { x: -9999, y: -9999 };
    let points = [];
    let raf = 0;
    let running = false;
    const resize = () => {
      canvas.width = canvas.offsetWidth;
      canvas.height = canvas.offsetHeight;
      const count = Math.min(70, Math.floor((canvas.width * canvas.height) / 22000));
      points = Array.from({ length: count }, () => ({
        x: Math.random() * canvas.width,
        y: Math.random() * canvas.height,
        vx: (Math.random() - 0.5) * 0.35,
        vy: (Math.random() - 0.5) * 0.35,
      }));
    };
    const step = () => {
      if (!running) return;
      ctx.clearRect(0, 0, canvas.width, canvas.height);
      for (const p of points) {
        p.x += p.vx;
        p.y += p.vy;
        if (p.x < 0 || p.x > canvas.width) p.vx *= -1;
        if (p.y < 0 || p.y > canvas.height) p.vy *= -1;
        const dx = p.x - mouse.x;
        const dy = p.y - mouse.y;
        const dist = Math.hypot(dx, dy);
        if (dist < 120 && dist > 0) {
          p.x += (dx / dist) * 0.6;
          p.y += (dy / dist) * 0.6;
        }
      }
      for (let i = 0; i < points.length; i++) {
        for (let j = i + 1; j < points.length; j++) {
          const a = points[i];
          const b = points[j];
          const dist = Math.hypot(a.x - b.x, a.y - b.y);
          if (dist < 130) {
            ctx.strokeStyle = `rgba(232, 27, 48, ${(1 - dist / 130) * 0.28})`;
            ctx.beginPath();
            ctx.moveTo(a.x, a.y);
            ctx.lineTo(b.x, b.y);
            ctx.stroke();
          }
        }
      }
      ctx.fillStyle = 'rgba(236, 235, 243, 0.75)';
      for (const p of points) {
        ctx.beginPath();
        ctx.arc(p.x, p.y, 1.4, 0, Math.PI * 2);
        ctx.fill();
      }
      raf = requestAnimationFrame(step);
    };
    const setRunning = (on) => {
      if (on === running) return;
      running = on;
      if (on) raf = requestAnimationFrame(step);
      else cancelAnimationFrame(raf);
    };
    canvas.parentElement.addEventListener('mousemove', (event) => {
      const rect = canvas.getBoundingClientRect();
      mouse.x = event.clientX - rect.left;
      mouse.y = event.clientY - rect.top;
    });
    canvas.parentElement.addEventListener('mouseleave', () => {
      mouse.x = -9999;
      mouse.y = -9999;
    });
    new IntersectionObserver((entries) => setRunning(entries[0].isIntersecting)).observe(canvas);
    document.addEventListener('visibilitychange', () => setRunning(!document.hidden));
    window.addEventListener('resize', resize);
    resize();
    setRunning(true);
  }

  // Coverflow carousel.
  const carousel = document.querySelector('#carousel');
  if (carousel) {
    const slides = [...carousel.querySelectorAll('.carousel-slide')];
    const dotsBox = carousel.querySelector('.carousel-dots');
    let index = 0;
    let timer = 0;
    const dots = slides.map((_, i) => {
      const dot = document.createElement('button');
      dot.type = 'button';
      dot.setAttribute('aria-label', `Imagem ${i + 1}`);
      dot.addEventListener('click', () => go(i, true));
      dotsBox.append(dot);
      return dot;
    });
    const render = () => {
      slides.forEach((slide, i) => {
        let offset = i - index;
        if (offset > slides.length / 2) offset -= slides.length;
        if (offset < -slides.length / 2) offset += slides.length;
        const abs = Math.abs(offset);
        slide.style.transform = `translateX(calc(-50% + ${offset * 62}%)) scale(${1 - abs * 0.13}) rotateY(${offset * -16}deg)`;
        slide.style.opacity = abs > 2 ? '0' : `${1 - abs * 0.35}`;
        slide.style.zIndex = `${10 - abs}`;
        slide.style.pointerEvents = abs === 0 ? 'auto' : 'none';
      });
      dots.forEach((dot, i) => dot.classList.toggle('active', i === index));
    };
    const go = (next, manual = false) => {
      index = ((next % slides.length) + slides.length) % slides.length;
      render();
      if (manual) restart();
    };
    const restart = () => {
      clearInterval(timer);
      timer = setInterval(() => go(index + 1), 4200);
    };
    carousel.querySelector('.prev').addEventListener('click', () => go(index - 1, true));
    carousel.querySelector('.next').addEventListener('click', () => go(index + 1, true));
    carousel.addEventListener('mouseenter', () => clearInterval(timer));
    carousel.addEventListener('mouseleave', restart);
    let touchX = null;
    carousel.addEventListener('touchstart', (e) => { touchX = e.touches[0].clientX; }, { passive: true });
    carousel.addEventListener('touchend', (e) => {
      if (touchX === null) return;
      const dx = e.changedTouches[0].clientX - touchX;
      if (Math.abs(dx) > 40) go(index + (dx < 0 ? 1 : -1), true);
      touchX = null;
    }, { passive: true });
    carousel.setAttribute('tabindex', '0');
    carousel.addEventListener('keydown', (e) => {
      if (e.key === 'ArrowLeft') go(index - 1, true);
      if (e.key === 'ArrowRight') go(index + 1, true);
    });
    new IntersectionObserver((entries) => {
      if (entries[0].isIntersecting) restart();
      else clearInterval(timer);
    }).observe(carousel);
    render();
  }
})();

// Smooth inertial scrolling (Lenis-style) for mouse wheels.
(() => {
  if (!window.matchMedia('(hover: hover) and (pointer: fine)').matches) return;
  let target = window.scrollY;
  let current = window.scrollY;
  let raf = 0;
  let animating = false;

  const maxScroll = () => document.documentElement.scrollHeight - innerHeight;
  const clamp = (value) => Math.max(0, Math.min(value, maxScroll()));

  const step = () => {
    current += (target - current) * 0.1;
    if (Math.abs(target - current) < 0.5) {
      current = target;
      animating = false;
      window.scrollTo(0, current);
      return;
    }
    window.scrollTo(0, current);
    raf = requestAnimationFrame(step);
  };
  const kick = () => {
    if (!animating) {
      animating = true;
      raf = requestAnimationFrame(step);
    }
  };

  window.addEventListener(
    'wheel',
    (event) => {
      if (event.ctrlKey) return; // keep pinch-zoom native
      event.preventDefault();
      const delta = event.deltaMode === 1 ? event.deltaY * 33 : event.deltaY;
      target = clamp(target + delta);
      kick();
    },
    { passive: false },
  );

  // Keep in sync with scrollbar drags, keyboard and anchor jumps.
  window.addEventListener(
    'scroll',
    () => {
      if (!animating) {
        target = window.scrollY;
        current = window.scrollY;
      }
    },
    { passive: true },
  );
  window.addEventListener('resize', () => {
    target = clamp(target);
  });
  document.documentElement.classList.add('smooth-scroll');
  for (const link of document.querySelectorAll('a[href^="#"]')) {
    link.addEventListener('click', (event) => {
      const id = link.getAttribute('href').slice(1);
      const el = id ? document.getElementById(id) : null;
      if (!el) return;
      event.preventDefault();
      target = clamp(el.getBoundingClientRect().top + window.scrollY - 84);
      kick();
      history.replaceState(null, '', `#${id}`);
    });
  }
})();

// Mobile sticky download bar appears after the hero.
(() => {
  const bar = document.querySelector('#mobile-download');
  if (!bar) return;
  const onScroll = () => bar.classList.toggle('show', window.scrollY > 520);
  window.addEventListener('scroll', onScroll, { passive: true });
  onScroll();
})();

// Live social proof from the GitHub API (stars + total downloads).
(async () => {
  const el = document.querySelector('#social-proof');
  if (!el) return;
  try {
    const [repoRes, releasesRes] = await Promise.all([
      fetch('https://api.github.com/repos/DaviFernandesDaSilva/ClipaAe'),
      fetch('https://api.github.com/repos/DaviFernandesDaSilva/ClipaAe/releases'),
    ]);
    if (!repoRes.ok || !releasesRes.ok) return;
    const repo = await repoRes.json();
    const releases = await releasesRes.json();
    const stars = repo.stargazers_count || 0;
    const downloads = releases.reduce(
      (sum, release) => sum + release.assets.reduce((s, asset) => s + (asset.download_count || 0), 0),
      0,
    );
    const parts = [];
    if (downloads >= 5) parts.push(`<strong>${downloads.toLocaleString('pt-BR')}</strong> downloads`);
    if (stars >= 5) parts.push(`<span class="star">★</span> <strong>${stars.toLocaleString('pt-BR')}</strong> no GitHub`);
    el.innerHTML = parts.length
      ? `${parts.join(' · ')} · <a href="https://github.com/DaviFernandesDaSilva/ClipaAe" target="_blank" rel="noopener">código aberto</a>`
      : `Grátis e <a href="https://github.com/DaviFernandesDaSilva/ClipaAe" target="_blank" rel="noopener">código aberto no GitHub</a>`;
    el.hidden = false;
  } catch {
    // Social proof is decorative; stay hidden when the API is unreachable.
  }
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
