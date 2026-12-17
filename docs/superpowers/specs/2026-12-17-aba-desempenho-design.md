# Aba Desempenho nas Configurações — design

Data: 2026-12-17 · Status: aprovado por Davi (conversa de 2026-12-17 18:03 -03)

## Intenção

O ClipaAe vende leveza ("app de 6–10 MB"), mas o usuário não tem onde ver isso
dentro do app. A aba Desempenho mostra, ao vivo, quanto o recorder está usando
de verdade — memória do processo separada do buffer, uso do buffer contra o
teto, encoder em uso, bitrate medido e frames descartados — pra o usuário
confiar no número e saber qual alavanca puxar se quiser usar menos.

## Objetivos

1. Seção "Desempenho" nas Configurações com dados ao vivo do recorder,
   atualizando a cada 1s enquanto o modal está aberto.
2. Números honestos e separados: memória do processo do recorder (total),
   bytes do buffer de replay, e a diferença como "app" (processo base).
3. Uso do buffer: MB ocupados, segundos guardados, teto de 512 MiB, barra de
   ocupação.
4. Encoder em uso (nome amigável: NVENC/AMF/QSV/software) e bitrate efetivo
   medido (bytes codificados ÷ janela), ao lado do alvo do preset.
5. Frames descartados desde o início da sessão de captura.
6. Estimativas derivadas das configurações atuais: tamanho de um clip de
   `buffer_secs` no preset atual e tamanho da cópia Ctrl+V no alvo escolhido.
7. Dica embutida ligando os números às alavancas (preset Economia, buffer
   menor).
8. Recorder parado/desligado: mostrar as estimativas das configurações e um
   aviso de que os números ao vivo voltam ao ligar o clipper. Nunca mostrar
   zeros como se fossem medição.

## Não-objetivos

- Gráficos históricos ou persistência de estatísticas entre sessões.
- Estatísticas por jogo ou por clip.
- Mudar qualquer comportamento de captura/encode (a aba só observa).
- Métricas de GPU/CPU do sistema (uso de GPU, temperatura).

## Restrições

- Custo de medição ~zero: nenhum polling novo além do `get_recorder_status`
  que a UI já faz; contadores incrementais no recorder, sem alocação por frame.
- O status via IPC (`RecorderStatus` em `crates/common/src/ipc.rs`) é o canal;
  campos novos entram com `#[serde(default)]` pra não quebrar compatibilidade
  entre UI e recorder de versões vizinhas.
- Memória do processo: o recorder reporta a própria (WorkingSet via
  `K32GetProcessMemoryInfo`/`GetProcessMemoryInfo` no Windows). Fora do
  Windows, campo ausente e a UI esconde a linha.
- Textos em PT-BR e EN (locales existentes), números formatados com separador
  do locale.
- A aba não pode segurar o modal: status indisponível degrada pra estimativas.

## Abordagens consideradas

**A) Dados ao vivo via status do recorder (escolhida).** O recorder expõe
estatísticas no `RecorderStatus`; a UI lê no polling que já existe. É o único
jeito de mostrar RAM real, bitrate medido e frames descartados.

**B) Só estimativas calculadas na UI.** Sem tocar no recorder. Rejeitada por
Davi: vira calculadora, não medidor — e não prova a leveza que é o argumento
do app.

**C) Endpoint IPC novo só de estatísticas.** Separaria o tráfego, mas duplica
canal e ciclo de vida; o status já é consultado na mesma cadência. Rejeitada
por complexidade sem ganho.

## Design

### Recorder (`apps/recorder`)

Novo bloco de estatísticas mantido junto da sessão de captura:

- `buffer_bytes`: soma dos bytes dos pacotes no `RingBuffer`
  (`apps/recorder/src/packet_sink.rs`), mantida incrementalmente na
  inserção/expulsão — O(1) por pacote, sem varrer o buffer.
- `buffer_secs_held`: duração coberta pelos pacotes atuais (último timestamp
  − primeiro), em segundos com uma casa decimal.
- `encoder_name`: inferido do `VendorId` DXGI do adaptador (detecção que já
  existe em `encoder_avg_bitrate`): 0x10de → "NVENC (placa NVIDIA)",
  0x1002 → "AMF (placa AMD)", 0x8086 → "QSV (placa Intel)", outro →
  "Hardware (placa desconhecida)". O SinkWriter escolhe o transform
  internamente e não expõe qual foi; a inferência por placa é a decisão
  consciente (decisão de Davi, 2026-12-17) — enumerar MFTs via `MFTEnumEx`
  foi rejeitado por custo/risco sem ganho real. Sem adaptador de hardware,
  "Software (Microsoft H.264)".
- `measured_bitrate_bps`: janela móvel de 5s sobre os bytes de vídeo
  codificados que entram no buffer (contador de bytes + timestamp; cálculo na
  leitura do status).
- `dropped_frames`: descartes de captura — frames que chegaram e não viraram
  pacote (`busy_drops` + `superseded`, hoje contados só no diagnostics
  opt-in; passam a contadores sempre-ligados). Acumula enquanto o clipper
  estiver ligado, **inclusive através de reinícios do watchdog**; zera ao
  desligar/ligar o clipper ou trocar de alvo de captura (decisão de Davi,
  2026-12-17). Falha de escrita do encoder após o retry segue o caminho
  atual (erro → watchdog), não vira "drop" contado.
- `process_memory_bytes`: WorkingSet do próprio processo no momento do
  status (Windows; `None` fora dele).
- `out_width`/`out_height`: dimensões de saída da captura ativa, pra UI
  calcular o bitrate alvo exato com `target_bitrate` espelhado em TS.

`RecorderStatus` ganha `perf: Option<PerfStats>` com os campos acima
(`#[serde(default)]`). `status_snapshot()` preenche a partir dos contadores;
sem sessão ativa, `perf` é `None`.

### Interface (`apps/ui`)

- Nova seção "Desempenho" no `SettingsModal`, seguindo o padrão visual das
  seções existentes, posicionada depois de Vídeo.
- Enquanto o modal está aberto, lê o status a cada 1s (reaproveita
  `getRecorderStatus`; o polling global do `App.tsx` continua como está).
- Linhas:
  - **Recorder:** total MB (processo) com a decomposição
    "(app ~X MB + buffer Y MB)", onde app = processo − buffer (nunca
    negativo; se buffer > processo por arredondamento, app mostra "—").
  - **Buffer:** "Y MB de 512 MiB · Zs de {buffer_secs}s guardados" + barra de
    ocupação (Y/512).
  - **Encoder:** nome + bitrate medido em Mbps com uma casa, ao lado do alvo
    do preset ("alvo 30 Mbps" via `target_bitrate_bps` das configurações).
  - **Frames descartados:** número da sessão; 0 é o esperado.
  - **Estimativas:** clip de `buffer_secs` ≈ bitrate alvo × segundos ÷ 8;
    cópia Ctrl+V ≈ alvo escolhido (19/49/sem limite → "sem limite" mostra o
    tamanho do clip). Reagem ao rascunho das configurações (draft), não só ao
    salvo — mudar qualidade/FPS/buffer atualiza na hora. O bitrate alvo usa
    `target_bitrate` espelhado em TS: com captura ativa, largura real do
    `PerfStats` (exato); parado, assume 16:9 a partir da altura do rascunho
    e o número leva "~" de aproximado (decisão de Davi, 2026-12-17).
  - **Dica:** texto fixo curto ligando preset/buffer ao consumo.
- Sem `perf` (recorder parado): linhas ao vivo somem, fica o aviso + as
  estimativas + a dica.
- i18n: chaves `settings.perf.*` em PT-BR e EN.

### Testes

- Recorder/common: serialização do `RecorderStatus` com e sem `perf`
  (compatibilidade), janela de bitrate (bytes/tempo), contador de bytes do
  RingBuffer sob inserção/expulsão.
- UI (Playwright, padrão dos testes existentes): seção renderiza com status
  mockado com `perf`, sem `perf` mostra aviso+estimativas, estimativas mudam
  ao trocar o preset no rascunho.

## Decisões de Davi

- Dados ao vivo do recorder atualizando na tela (não só estimativas).
- Conteúdo e layout conforme o esboço aprovado em 2026-12-17 18:03 -03.
- Encoder inferido pela placa, rotulado com a placa (2026-12-17 18:05 -03).
- Frames descartados = descartes de captura, acumulando através de
  reinícios do watchdog (2026-12-17 18:05 -03).
- Estimativas: largura real ao vivo; 16:9 assumido com "~" quando parado
  (2026-12-17 18:05 -03).

## Fica pro construtor

- Nome exato dos campos e onde os contadores moram (desde que O(1) por pacote
  e sem alocação por frame).
- Janela do bitrate medido (5s é a referência; ajustar se ficar ruidoso).
- Formatação fina dos números (casas decimais, separadores) seguindo o locale.
