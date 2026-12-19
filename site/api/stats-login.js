// POST /api/stats-login - entra no painel privado de estatisticas.
//
// Corpo esperado: { "password": "..." }
// A senha vem da variavel STATS_PASSWORD. O cookie guarda so um HMAC
// da senha, nunca a senha em si. Senha errada responde 401 generico
// depois de um atraso curto.

import {
  delay,
  getStatsPassword,
  readJsonBody,
  safeEqualString,
  sendJson,
  setStatsCookie,
} from './_lib.js';

export default async function handler(req, res) {
  res.setHeader('Cache-Control', 'no-store');

  if (req.method !== 'POST') {
    res.setHeader('Allow', 'POST');
    sendJson(res, 405, { ok: false, error: 'method_not_allowed' });
    return;
  }

  const expectedPassword = getStatsPassword();
  if (!expectedPassword) {
    sendJson(res, 503, { ok: false, error: 'stats_locked' });
    return;
  }

  const body = await readJsonBody(req);
  const password = body && typeof body.password === 'string' ? body.password : '';
  if (!safeEqualString(password, expectedPassword)) {
    await delay(500);
    sendJson(res, 401, { ok: false, error: 'unauthorized' });
    return;
  }

  setStatsCookie(res, expectedPassword);
  sendJson(res, 200, { ok: true });
}
