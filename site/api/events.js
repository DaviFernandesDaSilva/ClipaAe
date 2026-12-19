// POST /api/events - recebe lotes de eventos anonimos do app desktop.
//
// Corpo esperado (JSON):
// {
//   "install_id": "uuid-aleatorio-da-instalacao",
//   "app_version": "0.1.6",
//   "os_version": "Windows 11",
//   "events": [{ "type": "heartbeat", "ts": 1766100000, "count": 1 }]
// }
//
// Tipos aceitos: heartbeat, clip_saved, app_open. Lote com no maximo
// 100 eventos. O header x-clipaae-key precisa bater com a variavel
// CLIPAAE_APP_KEY; se a variavel nao existir, qualquer chave passa.
// Nenhum IP e lido ou gravado. O app desktop nao precisa de CORS de
// navegador, entao nao liberamos origens: requisicoes OPTIONS recebem
// 204 sem cabecalhos de CORS e navegadores de terceiros ficam de fora.

import {
  ALLOWED_TYPES,
  MAX_BATCHES_PER_HOUR,
  MAX_EVENTS_PER_BATCH,
  ensureSchema,
  getClient,
  nowSec,
  sendJson,
  toNumber,
} from './_lib.js';

const UUID_RE =
  /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;

function cleanText(value, maxLen) {
  if (typeof value !== 'string') return null;
  const trimmed = value.trim().slice(0, maxLen);
  return trimmed || null;
}

// Aceita ts em segundos ou milissegundos. Valores fora da janela
// plausivel (mais de 30 dias no passado ou mais de 1 dia no futuro)
// caem para o instante atual, para nao poluir as estatisticas.
function cleanTs(value, now) {
  let ts = Number(value);
  if (!Number.isFinite(ts) || ts <= 0) return now;
  if (ts > 1e12) ts = Math.floor(ts / 1000);
  ts = Math.floor(ts);
  if (ts < now - 30 * 86400 || ts > now + 86400) return now;
  return ts;
}

function cleanCount(value) {
  const n = Math.floor(Number(value));
  if (!Number.isFinite(n) || n < 1) return 1;
  return Math.min(n, 1000);
}

async function readBody(req) {
  if (req.body !== undefined && req.body !== null) {
    if (typeof req.body === 'string') {
      try {
        return JSON.parse(req.body);
      } catch {
        return null;
      }
    }
    return req.body;
  }
  const chunks = [];
  for await (const chunk of req) chunks.push(chunk);
  if (!chunks.length) return null;
  try {
    return JSON.parse(Buffer.concat(chunks).toString('utf8'));
  } catch {
    return null;
  }
}

export default async function handler(req, res) {
  if (req.method === 'OPTIONS') {
    res.statusCode = 204;
    res.end();
    return;
  }
  if (req.method !== 'POST') {
    res.setHeader('Allow', 'POST');
    sendJson(res, 405, { ok: false, error: 'method_not_allowed' });
    return;
  }

  const expectedKey = process.env.CLIPAAE_APP_KEY;
  if (expectedKey && req.headers['x-clipaae-key'] !== expectedKey) {
    sendJson(res, 401, { ok: false, error: 'unauthorized' });
    return;
  }

  const db = getClient();
  if (!db) {
    sendJson(res, 500, { ok: false, error: 'not_configured' });
    return;
  }

  const body = await readBody(req);
  if (!body || typeof body !== 'object') {
    sendJson(res, 400, { ok: false, error: 'invalid_json' });
    return;
  }

  const installId = typeof body.install_id === 'string' ? body.install_id.trim() : '';
  if (!UUID_RE.test(installId)) {
    sendJson(res, 400, { ok: false, error: 'invalid_install_id' });
    return;
  }

  if (!Array.isArray(body.events) || body.events.length === 0) {
    sendJson(res, 400, { ok: false, error: 'invalid_events' });
    return;
  }
  if (body.events.length > MAX_EVENTS_PER_BATCH) {
    sendJson(res, 400, { ok: false, error: 'batch_too_large' });
    return;
  }

  const now = nowSec();
  const appVersion = cleanText(body.app_version, 64);
  const osVersion = cleanText(body.os_version, 64);
  const rows = [];
  for (const event of body.events) {
    if (!event || typeof event !== 'object') continue;
    if (!ALLOWED_TYPES.has(event.type)) continue;
    rows.push({
      type: event.type,
      count: cleanCount(event.count),
      ts: cleanTs(event.ts, now),
    });
  }
  if (!rows.length) {
    sendJson(res, 400, { ok: false, error: 'no_valid_events' });
    return;
  }

  try {
    await ensureSchema(db);

    // Limite simples: no maximo 30 lotes por hora por instalacao,
    // contados com um SELECT na tabela de lotes.
    const rate = await db.execute({
      sql: 'SELECT COUNT(*) AS n FROM rate_batches WHERE install_id = ? AND ts >= ?',
      args: [installId, now - 3600],
    });
    if (toNumber(rate.rows[0]?.n) >= MAX_BATCHES_PER_HOUR) {
      sendJson(res, 429, { ok: false, error: 'rate_limited' });
      return;
    }

    const statements = [
      {
        sql: 'INSERT INTO rate_batches (install_id, ts) VALUES (?, ?)',
        args: [installId, now],
      },
      // Limpeza barata: lotes com mais de 2 horas nao servem mais.
      {
        sql: 'DELETE FROM rate_batches WHERE install_id = ? AND ts < ?',
        args: [installId, now - 7200],
      },
    ];
    for (const row of rows) {
      statements.push({
        sql: `INSERT INTO events (install_id, type, count, app_version, os_version, ts)
              VALUES (?, ?, ?, ?, ?, ?)`,
        args: [installId, row.type, row.count, appVersion, osVersion, row.ts],
      });
    }
    await db.batch(statements, 'write');

    res.setHeader('Cache-Control', 'no-store');
    sendJson(res, 200, { ok: true, inserted: rows.length });
  } catch (err) {
    console.error('events: falha ao gravar lote', err);
    sendJson(res, 500, { ok: false, error: 'db_error' });
  }
}
