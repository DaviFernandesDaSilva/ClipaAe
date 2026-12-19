// Helpers compartilhados das funcoes de analytics do ClipaAe.
//
// Variaveis de ambiente (Vercel > Settings > Environment Variables):
// - TURSO_DATABASE_URL: URL do banco Turso (ex.: libsql://clipaae-xxx.turso.io)
// - TURSO_AUTH_TOKEN: token de acesso do banco Turso
// - CLIPAAE_APP_KEY: chave que o app envia no header x-clipaae-key.
//   Se a variavel nao estiver definida, qualquer chave e aceita (modo
//   aberto, util em desenvolvimento). Em producao, defina a variavel.
//
// Privacidade: nenhum IP, nome, email ou conteudo de clip e gravado.
// So guardamos um UUID aleatorio de instalacao, o tipo do evento,
// a contagem, a versao do app, a versao do sistema e o instante (ts).

import { createClient } from '@libsql/client';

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

export function sendJson(res, status, body) {
  res.statusCode = status;
  res.setHeader('Content-Type', 'application/json; charset=utf-8');
  res.end(JSON.stringify(body));
}

export function toNumber(value) {
  if (value === null || value === undefined) return 0;
  return Number(value);
}
