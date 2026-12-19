// POST /api/stats-logout - sai do painel privado de estatisticas.

import { clearStatsCookie, sendJson } from './_lib.js';

export default function handler(req, res) {
  res.setHeader('Cache-Control', 'no-store');

  if (req.method !== 'POST') {
    res.setHeader('Allow', 'POST');
    sendJson(res, 405, { ok: false, error: 'method_not_allowed' });
    return;
  }

  clearStatsCookie(res);
  sendJson(res, 200, { ok: true });
}
