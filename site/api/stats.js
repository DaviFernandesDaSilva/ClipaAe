// GET /api/stats - numeros agregados do painel privado do ClipaAe.
//
// Resposta:
// {
//   "online_now": 3,
//   "users_today": 17,
//   "users_yesterday": 12,
//   "users_total": 140,
//   "clips_today": 42,
//   "clips_yesterday": 30,
//   "clips_total": 1234,
//   "series_30d": [{ "date": "2026-12-18", "dau": 17, "clips": 42 }],
//   "versions": [{ "version": "0.1.6", "users": 90 }],
//   "retention": { "d1": 31.3, "d7": 12.5, "d1_cohort_days": 4, "d7_cohort_days": 2 },
//   "generated_at": 1766100000
// }
//
// Definicoes:
// - online_now: instalacoes distintas com heartbeat nos ultimos 10 min.
// - "hoje" e "ontem": dias em America/Sao_Paulo, calculados com offset
//   fixo de -03:00 (sem horario de verao no Brasil desde 2019 - ver _lib.js).
// - series_30d: ultimos 30 dias incluindo hoje, usuarios ativos (dau)
//   e clips salvos por dia.
// - versions: usuarios distintos por versao do app nos ultimos 30 dias,
//   do maior pro menor. Quem atualizou no periodo conta em cada versao
//   que usou. Versao ausente vira "desconhecida".
// - retention.d1 / d7: para cada dia de coorte, a fracao dos usuarios
//   ativos naquele dia que tambem estavam ativos 1 (ou 7) dias depois.
//   O valor final e a media simples dessas taxas nos ultimos 14 dias de
//   coorte aplicaveis (com pelo menos 1 usuario ativo e com o dia de
//   retorno ja encerrado - o dia de hoje, ainda incompleto, nunca e
//   dia de retorno). Sem nenhum dia aplicavel, o valor e null.
// Nenhum install_id sai daqui: so contagens agregadas.

import {
  ONLINE_WINDOW_SEC,
  ensureSchema,
  getClient,
  nowSec,
  requireStatsAuth,
  sendJson,
  spDateString,
  startOfTodaySp,
  toNumber,
} from './_lib.js';

const DAY_SEC = 86400;
const RETENTION_WINDOW_DAYS = 90;
const RETENTION_MAX_COHORT_DAYS = 14;

async function scalar(db, sql, args) {
  const result = await db.execute({ sql, args });
  return toNumber(result.rows[0]?.v);
}

// Retencao D<lag>: media das taxas diarias dos ultimos dias de coorte
// aplicaveis. activeByDay: Map<indiceDoDia, Set<install_id>>, com o
// indice contando dias desde o inicio da janela (hoje = ultimo indice).
function retentionRate(activeByDay, todayIdx, lag) {
  const rates = [];
  for (let d = todayIdx - lag - 1; d >= 0 && rates.length < RETENTION_MAX_COHORT_DAYS; d -= 1) {
    const cohort = activeByDay.get(d);
    if (!cohort || cohort.size === 0) continue;
    const returned = activeByDay.get(d + lag);
    let back = 0;
    if (returned) {
      for (const id of cohort) {
        if (returned.has(id)) back += 1;
      }
    }
    rates.push(back / cohort.size);
  }
  if (!rates.length) return { rate: null, cohortDays: 0 };
  const avg = rates.reduce((sum, r) => sum + r, 0) / rates.length;
  return { rate: Math.round(avg * 1000) / 10, cohortDays: rates.length };
}

export default async function handler(req, res) {
  if (req.method !== 'GET') {
    res.setHeader('Allow', 'GET');
    sendJson(res, 405, { ok: false, error: 'method_not_allowed' });
    return;
  }

  if (!requireStatsAuth(req, res)) return;

  const db = getClient();
  if (!db) {
    sendJson(res, 500, { ok: false, error: 'not_configured' });
    return;
  }

  try {
    await ensureSchema(db);

    const now = nowSec();
    const todayStart = startOfTodaySp(now);
    const yesterdayStart = todayStart - DAY_SEC;
    const seriesStart = todayStart - 29 * DAY_SEC;
    const retentionStart = todayStart - RETENTION_WINDOW_DAYS * DAY_SEC;
    const todayIdx = RETENTION_WINDOW_DAYS;

    const [
      onlineNow,
      usersToday,
      usersYesterday,
      usersTotal,
      clipsToday,
      clipsYesterday,
      clipsTotal,
      seriesResult,
      versionsResult,
      activityResult,
    ] = await Promise.all([
      scalar(
        db,
        `SELECT COUNT(DISTINCT install_id) AS v FROM events
         WHERE type = 'heartbeat' AND ts >= ?`,
        [now - ONLINE_WINDOW_SEC],
      ),
      scalar(
        db,
        `SELECT COUNT(DISTINCT install_id) AS v FROM events WHERE ts >= ?`,
        [todayStart],
      ),
      scalar(
        db,
        `SELECT COUNT(DISTINCT install_id) AS v FROM events
         WHERE ts >= ? AND ts < ?`,
        [yesterdayStart, todayStart],
      ),
      scalar(
        db,
        `SELECT COUNT(DISTINCT install_id) AS v FROM events`,
        [],
      ),
      scalar(
        db,
        `SELECT COALESCE(SUM(count), 0) AS v FROM events
         WHERE type = 'clip_saved' AND ts >= ?`,
        [todayStart],
      ),
      scalar(
        db,
        `SELECT COALESCE(SUM(count), 0) AS v FROM events
         WHERE type = 'clip_saved' AND ts >= ? AND ts < ?`,
        [yesterdayStart, todayStart],
      ),
      scalar(
        db,
        `SELECT COALESCE(SUM(count), 0) AS v FROM events
         WHERE type = 'clip_saved'`,
        [],
      ),
      db.execute({
        sql: `SELECT CAST((ts - ?) / 86400 AS INTEGER) AS d,
                     COUNT(DISTINCT install_id) AS dau,
                     COALESCE(SUM(CASE WHEN type = 'clip_saved' THEN count ELSE 0 END), 0) AS clips
              FROM events
              WHERE ts >= ?
              GROUP BY d`,
        args: [seriesStart, seriesStart],
      }),
      db.execute({
        sql: `SELECT COALESCE(NULLIF(TRIM(app_version), ''), 'desconhecida') AS version,
                     COUNT(DISTINCT install_id) AS users
              FROM events
              WHERE ts >= ?
              GROUP BY version
              ORDER BY users DESC, version ASC`,
        args: [seriesStart],
      }),
      db.execute({
        sql: `SELECT DISTINCT install_id,
                     CAST((ts - ?) / 86400 AS INTEGER) AS d
              FROM events
              WHERE ts >= ?`,
        args: [retentionStart, retentionStart],
      }),
    ]);

    const byDay = new Map();
    for (const row of seriesResult.rows) {
      byDay.set(toNumber(row.d), {
        dau: toNumber(row.dau),
        clips: toNumber(row.clips),
      });
    }
    const series30d = [];
    for (let d = 0; d < 30; d += 1) {
      const entry = byDay.get(d) || { dau: 0, clips: 0 };
      series30d.push({
        date: spDateString(seriesStart + d * DAY_SEC),
        dau: entry.dau,
        clips: entry.clips,
      });
    }

    const versions = versionsResult.rows.map((row) => ({
      version: String(row.version),
      users: toNumber(row.users),
    }));

    const activeByDay = new Map();
    for (const row of activityResult.rows) {
      const d = toNumber(row.d);
      if (!activeByDay.has(d)) activeByDay.set(d, new Set());
      activeByDay.get(d).add(String(row.install_id));
    }
    const d1 = retentionRate(activeByDay, todayIdx, 1);
    const d7 = retentionRate(activeByDay, todayIdx, 7);

    res.setHeader('Cache-Control', 'private, no-store');
    sendJson(res, 200, {
      online_now: onlineNow,
      users_today: usersToday,
      users_yesterday: usersYesterday,
      users_total: usersTotal,
      clips_today: clipsToday,
      clips_yesterday: clipsYesterday,
      clips_total: clipsTotal,
      series_30d: series30d,
      versions,
      retention: {
        d1: d1.rate,
        d7: d7.rate,
        d1_cohort_days: d1.cohortDays,
        d7_cohort_days: d7.cohortDays,
      },
      generated_at: now,
    });
  } catch (err) {
    console.error('stats: falha ao ler agregados', err);
    sendJson(res, 500, { ok: false, error: 'db_error' });
  }
}
