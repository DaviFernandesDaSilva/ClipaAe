// Helpers compartilhados das funcoes de analytics do ClipaAe.
//
// Variaveis de ambiente (Vercel > Settings > Environment Variables):
// - TURSO_DATABASE_URL: URL do banco Turso (ex.: libsql://clipaae-xxx.turso.io)
// - TURSO_AUTH_TOKEN: token de acesso do banco Turso
// - CLIPAAE_APP_KEY: chave que o app envia no header x-clipaae-key.
//   Se a variavel nao estiver definida, qualquer chave e aceita (modo
//   aberto, util em desenvolvimento). Em producao, defina a variavel.
// - STATS_PASSWORD: senha do painel privado de estatisticas. Sem ela,
//   /api/stats e /api/stats-login respondem 503 stats_locked.
//
// Privacidade: nenhum IP, nome, email ou conteudo de clip e gravado.
// So guardamos um UUID aleatorio de instalacao, o tipo do evento,
// a contagem, a versao do app, a versao do sistema e o instante (ts).

import { createClient } from '@libsql/client';
import { createHash, createHmac, timingSafeEqual } from 'node:crypto';

export const ALLOWED_TYPES = new Set(['heartbeat', 'clip_saved', 'app_open']);
export const MAX_EVENTS_PER_BATCH = 100;
export const MAX_BATCHES_PER_HOUR = 30;
export const ONLINE_WINDOW_SEC = 10 * 60;

// Fuso America/Sao_Paulo com offset fixo de -03:00. O Brasil nao usa
// horario de verao desde 2019, entao o offset fixo e suficiente e
// evita depender de tabelas de fuso no servidor.
export const SP_OFFSET_SEC = -3 * 3600;

let client = null;
let schemaReady = null;

export function getClient() {
  if (!client) {
    const url = process.env.TURSO_DATABASE_URL;
    if (!url) return null;
    client = createClient({ url, authToken: process.env.TURSO_AUTH_TOKEN });
  }
  return client;
}

export async function ensureSchema(db) {
  if (!schemaReady) {
    schemaReady = db.batch(
      [
        `CREATE TABLE IF NOT EXISTS events (
          id INTEGER PRIMARY KEY,
          install_id TEXT NOT NULL,
          type TEXT NOT NULL,
          count INTEGER NOT NULL DEFAULT 1,
          app_version TEXT,
          os_version TEXT,
          ts INTEGER NOT NULL
        )`,
        'CREATE INDEX IF NOT EXISTS idx_events_ts ON events (ts)',
        'CREATE INDEX IF NOT EXISTS idx_events_install_ts ON events (install_id, ts)',
        // Tabela interna so para o limite de lotes por hora. Nao guarda
        // nada alem do install_id e do instante de cada lote aceito.
        `CREATE TABLE IF NOT EXISTS rate_batches (
          install_id TEXT NOT NULL,
          ts INTEGER NOT NULL
        )`,
        'CREATE INDEX IF NOT EXISTS idx_rate_batches ON rate_batches (install_id, ts)',
      ],
      'write',
    );
  }
  return schemaReady;
}

export function nowSec() {
  return Math.floor(Date.now() / 1000);
}

// Inicio do dia de hoje em America/Sao_Paulo, em segundos Unix (UTC).
export function startOfTodaySp(now = nowSec()) {
  const spNow = new Date((now + SP_OFFSET_SEC) * 1000);
  const startUtcMs = Date.UTC(
    spNow.getUTCFullYear(),
    spNow.getUTCMonth(),
    spNow.getUTCDate(),
  );
  return Math.floor(startUtcMs / 1000) - SP_OFFSET_SEC;
}

// Data (YYYY-MM-DD) de um instante no fuso America/Sao_Paulo.
export function spDateString(tsSec) {
  const d = new Date((tsSec + SP_OFFSET_SEC) * 1000);
  const y = d.getUTCFullYear();
  const m = String(d.getUTCMonth() + 1).padStart(2, '0');
  const day = String(d.getUTCDate()).padStart(2, '0');
  return `${y}-${m}-${day}`;
}

export const STATS_COOKIE_NAME = 'clipaae_stats';
export const STATS_COOKIE_MAX_AGE_SEC = 30 * 24 * 60 * 60;

function sha256(value) {
  return createHash('sha256').update(String(value), 'utf8').digest();
}

// Compara textos sem vazar o ponto da diferenca pelo tempo de resposta.
// Hash antes da comparacao mantem os dois lados sempre com 32 bytes.
export function safeEqualString(left, right) {
  return timingSafeEqual(sha256(left), sha256(right));
}

export function getStatsPassword() {
  const password = process.env.STATS_PASSWORD;
  return typeof password === 'string' && password.length > 0 ? password : null;
}

export function statsCookieValue(password) {
  return createHmac('sha256', password).update('clipaae-stats-v1').digest('hex');
}

function parseCookies(req) {
  const header = req.headers?.cookie;
  const cookies = new Map();
  if (typeof header !== 'string') return cookies;
  for (const part of header.split(';')) {
    const eq = part.indexOf('=');
    if (eq <= 0) continue;
    const name = part.slice(0, eq).trim();
    const value = part.slice(eq + 1).trim();
    if (name) cookies.set(name, value);
  }
  return cookies;
}

export function isStatsAuthorized(req) {
  const password = getStatsPassword();
  if (!password) return false;
  const cookie = parseCookies(req).get(STATS_COOKIE_NAME) || '';
  return safeEqualString(cookie, statsCookieValue(password));
}

export function setStatsCookie(res, password) {
  res.setHeader(
    'Set-Cookie',
    `${STATS_COOKIE_NAME}=${statsCookieValue(password)}; HttpOnly; Secure; SameSite=Strict; Path=/; Max-Age=${STATS_COOKIE_MAX_AGE_SEC}`,
  );
}

export function clearStatsCookie(res) {
  res.setHeader(
    'Set-Cookie',
    `${STATS_COOKIE_NAME}=; HttpOnly; Secure; SameSite=Strict; Path=/; Max-Age=0`,
  );
}

export function requireStatsAuth(req, res) {
  if (!getStatsPassword()) {
    res.setHeader('Cache-Control', 'no-store');
    sendJson(res, 503, { ok: false, error: 'stats_locked' });
    return false;
  }
  if (!isStatsAuthorized(req)) {
    res.setHeader('Cache-Control', 'no-store');
    sendJson(res, 401, { ok: false, error: 'unauthorized' });
    return false;
  }
  return true;
}

export async function readJsonBody(req) {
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

export function delay(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

export function sendJson(res, status, body) {
  res.statusCode = status;
  res.setHeader('Content-Type', 'application/json; charset=utf-8');
  res.end(JSON.stringify(body));
}

export function toNumber(value) {
  if (value === null || value === undefined) return 0;
  return Number(value);
}
