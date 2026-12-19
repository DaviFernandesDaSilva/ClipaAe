//! Telemetria anonima do ClipaAe.
//!
//! O que sai da maquina, e so isso: o `install_id` (UUID gerado uma
//! vez), a versao do app, a versao do Windows e contagens de eventos
//! (`app_open`, `heartbeat`, `clip_saved` com a quantidade). Sem
//! nome de jogo, sem nome de arquivo, sem usuario, sem IP no corpo
//! (o servidor nao deve guardar o IP da requisicao).
//!
//! Como funciona: uma fila em memoria com teto guarda os eventos;
//! a cada 5 minutos a thread da telemetria manda um lote JSON e, se
//! a rede falhar, os eventos voltam pra fila e tentam de novo no
//! proximo ciclo (fila offline, descartando o mais velho alem do
//! teto). Ao encerrar, uma tentativa final de envio. Tudo numa
//! thread propria com timeout curto: falha de rede e silencio total
//! e nada aqui bloqueia clip, hotkey ou UI.
//!
//! O toggle `telemetry_enabled` da config e relido a cada ciclo da
//! config compartilhada (o mesmo reload que o recorder ja faz via
//! IPC). Desligado: nao gera evento, nao envia e limpa a fila.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use encore_common::Config;

/// Endpoint que recebe os lotes (site do ClipaAe na Vercel).
const EVENTS_URL: &str = "https://clipaae.vercel.app/api/events";
/// Chave leve de ofuscacao: so separa trafego do app de curioso
/// qualquer. Nao e segredo de verdade e nao protege dado nenhum -
/// o payload nao tem dado pessoal pra proteger.
const APP_KEY: &str = "clipaae-app-v1";
/// Teto da fila em memoria. Alem disso, o evento mais velho cai.
const QUEUE_CAP: usize = 200;
/// Intervalo entre lotes (o heartbeat vai junto de cada lote).
const FLUSH_INTERVAL: Duration = Duration::from_secs(300);
/// Atraso do primeiro lote apos abrir o app (presenca aparece rapido
/// no painel sem virar martelada de rede).
const FIRST_FLUSH_DELAY: Duration = Duration::from_secs(10);
/// De quanto em quanto tempo a thread acorda pra reler o toggle e
/// checar o encerramento.
const TICK: Duration = Duration::from_secs(5);
/// Timeout total de cada tentativa de envio.
const HTTP_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Event {
    AppOpen,
    Heartbeat,
}

/// Lote retirado da fila pra uma tentativa de envio. Se o envio
/// falhar, o lote volta pra fila com `restore`.
#[derive(Debug, Default, PartialEq, Eq)]
struct Batch {
    events: VecDeque<Event>,
    clips: u64,
}

impl Batch {
    fn is_empty(&self) -> bool {
        self.events.is_empty() && self.clips == 0
    }
}

/// Fila de eventos + contador de clips aguardando o proximo lote.
/// Os clips nao viram um evento por clip: o lote leva um unico
/// `{type: clip_saved, count: N}`.
#[derive(Debug, Default)]
struct Queue {
    events: VecDeque<Event>,
    clips: u64,
}

impl Queue {
    fn push(&mut self, event: Event) {
        if self.events.len() >= QUEUE_CAP {
            self.events.pop_front();
        }
        self.events.push_back(event);
    }

    fn record_clip(&mut self) {
        self.clips = self.clips.saturating_add(1);
    }

    fn clear(&mut self) {
        self.events.clear();
        self.clips = 0;
    }

    /// Retira tudo que vai no proximo lote, zerando a fila.
    fn take_batch(&mut self) -> Batch {
        Batch {
            events: std::mem::take(&mut self.events),
            clips: std::mem::take(&mut self.clips),
        }
    }

    /// Devolve um lote cujo envio falhou. Os eventos antigos voltam
    /// na frente dos que chegaram durante a tentativa; o teto
    /// descarta os mais velhos, como sempre.
    fn restore(&mut self, batch: Batch) {
        let mut merged = batch.events;
        merged.extend(self.events.drain(..));
        while merged.len() > QUEUE_CAP {
            merged.pop_front();
        }
        self.events = merged;
        self.clips = self.clips.saturating_add(batch.clips);
    }
}

/// Monta o JSON do lote. Funcao pura: e o unico lugar que decide o
/// formato que sai da maquina.
fn build_payload(install_id: &str, app_version: &str, os_version: &str, batch: &Batch) -> serde_json::Value {
    let mut events: Vec<serde_json::Value> = batch
        .events
        .iter()
        .map(|event| match event {
            Event::AppOpen => serde_json::json!({ "type": "app_open" }),
            Event::Heartbeat => serde_json::json!({ "type": "heartbeat" }),
        })
        .collect();
    if batch.clips > 0 {
        events.push(serde_json::json!({ "type": "clip_saved", "count": batch.clips }));
    }
    serde_json::json!({
        "install_id": install_id,
        "app_version": app_version,
        "os_version": os_version,
        "events": events,
    })
}

/// Envia um lote. Erro vira so o texto do erro: quem chama decide
/// restaurar a fila e ficar quieto.
fn post_batch(payload: &serde_json::Value) -> Result<(), String> {
    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(HTTP_TIMEOUT))
        .build()
        .new_agent();
    agent
        .post(EVENTS_URL)
        .header("x-clipaae-key", APP_KEY)
        .send_json(payload)
        .map(|_| ())
        .map_err(|error| error.to_string())
}

/// Log de diagnostico da telemetria, so com CLIPAAE_TELEMETRY_DEBUG.
/// Sem a variavel, falha de rede nao aparece em lugar nenhum.
fn debug_log(message: String) {
    if std::env::var_os("CLIPAAE_TELEMETRY_DEBUG").is_some() {
        eprintln!("telemetria: {message}");
    }
}

pub struct Telemetry {
    queue: Arc<Mutex<Queue>>,
    /// Espelho do toggle da config, atualizado pela thread a cada
    /// ciclo. Quem registra clip so le este atomico - nenhum lock
    /// de config no caminho do salvamento.
    enabled: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

static GLOBAL: OnceLock<Arc<Telemetry>> = OnceLock::new();

impl Telemetry {
    /// Sobe a thread da telemetria e registra a instancia global
    /// que `record_clip_saved` usa. Chamar uma vez, depois do
    /// singleton do recorder (instancia duplicada nao conta duas
    /// vezes).
    pub fn start(config: Arc<Mutex<Config>>) -> Arc<Telemetry> {
        let queue = Arc::new(Mutex::new(Queue::default()));
        let enabled = Arc::new(AtomicBool::new(false));
        let stop = Arc::new(AtomicBool::new(false));
        let thread = {
            let queue = queue.clone();
            let enabled = enabled.clone();
            let stop = stop.clone();
            thread::spawn(move || run(config, queue, enabled, stop))
        };
        let telemetry = Arc::new(Telemetry {
            queue,
            enabled,
            stop,
            thread: Mutex::new(Some(thread)),
        });
        let _ = GLOBAL.set(telemetry.clone());
        telemetry
    }

    /// Conta um clip salvo. Barato e sem bloquear: atomico + um
    /// lock curto da fila, na thread do save worker (nunca na
    /// captura). Desligado, nao conta nada.
    fn record_clip_saved(&self) {
        if self.enabled.load(Ordering::Relaxed) {
            self.queue.lock().unwrap().record_clip();
        }
    }

    /// Encerra: pede a tentativa final de envio e espera a thread.
    /// A espera e limitada pelo timeout HTTP (5 s) no pior caso;
    /// sem rede, o erro costuma voltar bem antes disso.
    pub fn finish(&self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.lock().unwrap().take() {
            let _ = thread.join();
        }
    }
}

/// Ponto de entrada do save worker: um clip acabou de ser
/// publicado com sucesso. Sem telemetria iniciada (testes), nao
/// faz nada.
pub fn record_clip_saved() {
    if let Some(telemetry) = GLOBAL.get() {
        telemetry.record_clip_saved();
    }
}

fn run(config: Arc<Mutex<Config>>, queue: Arc<Mutex<Queue>>, enabled: Arc<AtomicBool>, stop: Arc<AtomicBool>) {
    let app_version = env!("CARGO_PKG_VERSION");
    let os_version = encore_common::processes::os_version_string();
    // Config ilegivel/sem permissao de escrita: o load nao consegue
    // persistir um install_id. Nesse caso raro, um id efemero por
    // sessao mantem a telemetria util sem inventar persistencia.
    let mut ephemeral_id: Option<String> = None;
    let mut was_enabled = false;
    let mut last_flush = Instant::now();

    loop {
        // A primeira volta roda na hora (app_open sem atraso); as
        // seguintes esperam um ciclo no fim do loop.
        let stopping = stop.load(Ordering::Relaxed);
        let (now_enabled, install_id) = {
            let cfg = config.lock().unwrap();
            (cfg.telemetry_enabled, cfg.install_id.clone())
        };
        enabled.store(now_enabled, Ordering::Relaxed);

        if !now_enabled {
            // Desligado em runtime: para de gerar, nao envia e
            // limpa o que estava esperando. O proximo ciclo de
            // envio recomeca do zero se religar.
            if was_enabled {
                queue.lock().unwrap().clear();
                was_enabled = false;
            }
            last_flush = Instant::now();
            if stopping {
                return;
            }
        } else {
            if !was_enabled {
                // Ligou (ou e a abertura do app): o app_open marca
                // a presenca desta sessao.
                queue.lock().unwrap().push(Event::AppOpen);
                was_enabled = true;
                // Primeiro lote sai em FIRST_FLUSH_DELAY, nao em 5 min.
                last_flush = Instant::now() - (FLUSH_INTERVAL - FIRST_FLUSH_DELAY);
            }
            let install_id = if install_id.trim().is_empty() {
                ephemeral_id.get_or_insert_with(encore_common::generate_install_id).clone()
            } else {
                install_id
            };
            if stopping {
                // Tentativa final ao encerrar, com o que tiver na fila.
                flush(&queue, &install_id, app_version, &os_version);
                return;
            }
            if last_flush.elapsed() >= FLUSH_INTERVAL {
                queue.lock().unwrap().push(Event::Heartbeat);
                flush(&queue, &install_id, app_version, &os_version);
                last_flush = Instant::now();
            }
        }
        // Espera o proximo ciclo; se o stop chegar no meio, a volta
        // seguinte trata o encerramento (com a tentativa final).
        wait_tick(&stop);
    }
}

/// Espera um ciclo em fatias curtas pra reagir rapido ao stop.
/// Retorna `true` se o encerramento foi pedido.
fn wait_tick(stop: &AtomicBool) -> bool {
    let slices = (TICK.as_millis() / 250).max(1);
    for _ in 0..slices {
        if stop.load(Ordering::Relaxed) {
            return true;
        }
        thread::sleep(Duration::from_millis(250));
    }
    stop.load(Ordering::Relaxed)
}

fn flush(queue: &Mutex<Queue>, install_id: &str, app_version: &str, os_version: &str) {
    let batch = queue.lock().unwrap().take_batch();
    if batch.is_empty() {
        return;
    }
    let payload = build_payload(install_id, app_version, os_version, &batch);
    match post_batch(&payload) {
        Ok(()) => debug_log("lote enviado".into()),
        Err(error) => {
            // Fila offline: o lote volta e tenta de novo no proximo
            // ciclo. Silencio total fora do log de diagnostico.
            debug_log(format!("envio falhou, lote restaurado ({error})"));
            queue.lock().unwrap().restore(batch);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fila_respeita_o_teto_descartando_o_mais_velho() {
        let mut queue = Queue::default();
        queue.push(Event::AppOpen);
        for _ in 0..QUEUE_CAP {
            queue.push(Event::Heartbeat);
        }
        assert_eq!(queue.events.len(), QUEUE_CAP);
        // O app_open, mais velho, caiu; so sobrou heartbeat.
        assert!(queue.events.iter().all(|event| *event == Event::Heartbeat));
    }

    #[test]
    fn lote_agrega_clips_num_unico_evento_com_contagem() {
        let mut queue = Queue::default();
        queue.push(Event::AppOpen);
        queue.record_clip();
        queue.record_clip();
        queue.record_clip();
        let batch = queue.take_batch();
        // A fila zera ao retirar o lote.
        assert!(queue.events.is_empty());
        assert_eq!(queue.clips, 0);
        let payload = build_payload("id-123", "0.1.7", "10.0.26100", &batch);
        assert_eq!(payload["install_id"], "id-123");
        assert_eq!(payload["app_version"], "0.1.7");
        assert_eq!(payload["os_version"], "10.0.26100");
        assert_eq!(
            payload["events"],
            serde_json::json!([
                { "type": "app_open" },
                { "type": "clip_saved", "count": 3 },
            ])
        );
    }

    #[test]
    fn lote_sem_clips_nao_leva_evento_clip_saved() {
        let batch = Batch {
            events: VecDeque::from([Event::Heartbeat]),
            clips: 0,
        };
        let payload = build_payload("id-123", "0.1.7", "10.0.26100", &batch);
        assert_eq!(payload["events"], serde_json::json!([{ "type": "heartbeat" }]));
    }

    #[test]
    fn restaurar_lote_que_falhou_preserva_ordem_e_contagem() {
        let mut queue = Queue::default();
        queue.push(Event::AppOpen);
        queue.record_clip();
        let failed = queue.take_batch();
        // Durante a tentativa de envio, chegou mais um clip e um heartbeat.
        queue.push(Event::Heartbeat);
        queue.record_clip();
        queue.restore(failed);
        let batch = queue.take_batch();
        assert_eq!(
            batch.events,
            VecDeque::from([Event::AppOpen, Event::Heartbeat])
        );
        assert_eq!(batch.clips, 2);
    }

    #[test]
    fn restaurar_respeita_o_teto_descartando_os_mais_velhos() {
        let mut queue = Queue::default();
        for _ in 0..QUEUE_CAP {
            queue.push(Event::Heartbeat);
        }
        let failed = Batch {
            events: VecDeque::from([Event::AppOpen]),
            clips: 0,
        };
        queue.restore(failed);
        assert_eq!(queue.events.len(), QUEUE_CAP);
        // O app_open restaurado era o mais velho: caiu no teto.
        assert!(queue.events.iter().all(|event| *event == Event::Heartbeat));
    }

    #[test]
    fn limpar_apaga_eventos_e_contagem() {
        let mut queue = Queue::default();
        queue.push(Event::AppOpen);
        queue.record_clip();
        queue.clear();
        assert!(queue.take_batch().is_empty());
    }
}
