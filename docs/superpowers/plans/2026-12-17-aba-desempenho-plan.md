# Aba Desempenho Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Aba "Desempenho" nas Configurações do ClipaAe mostrando ao vivo RAM do recorder (processo × buffer), uso do buffer, encoder, bitrate medido, frames descartados e estimativas de tamanho.

**Architecture:** O recorder passa a preencher um bloco `PerfStats` dentro do `RecorderStatus` que já viaja por IPC; a UI lê no polling existente e renderiza uma categoria nova no SettingsModal. Estimativas usam um espelho TS de `target_bitrate` reagindo ao rascunho das configurações.

**Tech Stack:** Rust (encore-common, encore-encode, apps/recorder), Tauri 2, React/TypeScript, Playwright.

**Spec:** `docs/superpowers/specs/2026-12-17-aba-desempenho-design.md`

## Global Constraints

- Campos novos no IPC com `#[serde(default)]` — UI e recorder de versões vizinhas não podem quebrar.
- Medição O(1) por pacote, sem alocação por frame; nenhum polling novo além do `get_recorder_status` existente (a aba relê a cada 1s com o modal aberto).
- Encoder inferido pelo VendorId DXGI, rotulado com a placa: `0x10de` → NVENC, `0x1002` → AMF, `0x8086` → QSV.
- Frames descartados = `busy_drops + superseded` de captura, acumulando através de reinícios do watchdog; zera ao desligar/ligar o clipper ou trocar o alvo.
- Estimativas: largura real com captura ativa; parado, 16:9 a partir da altura do rascunho com "~".
- Sem `perf` (recorder parado): nunca mostrar zeros como medição — aviso + estimativas.
- Textos PT-BR e EN via chaves `settings.perf.*` / `settings.cat.performance*`.
- Builds locais no PC do Davi; patches incrementais de um commit a partir da main dele; nunca `cargo fmt`.

## Review Focus

- Buffer maior que o WorkingSet reportado (arredondamento/timing) → "app" nunca negativo: mostra "—".
- Recorder antigo sem `perf` no JSON → UI degrada pra aviso+estimativas, sem erro.
- Sessão recém-iniciada com janela de bitrate vazia → bitrate mostra "—", não 0,0 Mbps.
- Reinício do watchdog no meio → `dropped_frames` não zera.
- Trocar preset/FPS/buffer no rascunho sem salvar → estimativas mudam na hora.

---

### Task 1: PerfStats no IPC

**Files:**
- Modify: `crates/common/src/ipc.rs` (struct `RecorderStatus` ~linha 49)
- Test: testes existentes de `crates/common` (mesmo arquivo ou módulo de testes do crate)

**Interfaces:**
- Produces: `pub struct PerfStats { pub buffer_bytes: u64, pub buffer_max_bytes: u64, pub buffer_secs_held: f32, pub encoder_name: String, pub measured_bitrate_bps: Option<u64>, pub dropped_frames: u64, pub process_memory_bytes: Option<u64>, pub out_width: u32, pub out_height: u32 }` com `Serialize/Deserialize/Clone/Debug/Default`; `RecorderStatus.perf: Option<PerfStats>` com `#[serde(default)]`.

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn status_without_perf_still_deserializes() {
    let json = r#"{"state":"Idle","target":null,"mode":"GameDetection","fps":60,"height":1080,"buffer_secs":60,"hotkey":"Alt+S","last_clip":null,"error":null,"audio_warnings":[null,null,null]}"#;
    let st: RecorderStatus = serde_json::from_str(json).unwrap();
    assert!(st.perf.is_none());
}

#[test]
fn perf_round_trips() {
    let perf = PerfStats { buffer_bytes: 165_000_000, buffer_max_bytes: 536_870_912, buffer_secs_held: 58.0, encoder_name: "NVENC (placa NVIDIA)".into(), measured_bitrate_bps: Some(29_800_000), dropped_frames: 0, process_memory_bytes: Some(174_000_000), out_width: 1920, out_height: 1080 };
    let back: PerfStats = serde_json::from_str(&serde_json::to_string(&perf).unwrap()).unwrap();
    assert_eq!(back.buffer_bytes, 165_000_000);
    assert_eq!(back.measured_bitrate_bps, Some(29_800_000));
}
```

(Ajustar o JSON do primeiro teste aos campos obrigatórios reais de `RecorderStatus` — ler a struct antes.)

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p encore-common perf` (com `PATH` incluindo `~/.cargo/bin`)
Expected: FAIL (PerfStats não existe)

- [ ] **Step 3: Implement `PerfStats` and `RecorderStatus.perf`**

Struct e campo conforme Interfaces; `perf` com `#[serde(default)]`.

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p encore-common`
Expected: PASS (todos)

- [ ] **Step 5: Commit**

```bash
git add crates/common/src/ipc.rs
git commit -m "IPC: PerfStats opcional no RecorderStatus"
```

---

### Task 2: Recorder preenche o PerfStats

**Files:**
- Modify: `apps/recorder/src/recorder.rs` (contadores `busy_drops`/`superseded` ~linhas 662–694; montagem do status)
- Modify: `apps/recorder/src/screen_recording.rs` (`status_snapshot` ~linha 139)
- Modify: `apps/recorder/src/encoder.rs` (nome do encoder a partir do VendorId, ao lado de `encoder_avg_bitrate` ~linha 119)
- Modify: `apps/recorder/src/packet_sink.rs` (janela de bitrate sobre os bytes que entram no RingBuffer)
- Test: testes existentes do recorder/encode

**Interfaces:**
- Consumes: `PerfStats` da Task 1; `RingBuffer::live_bytes()`, `max_bytes()`, `available_duration()` (`crates/encode/src/lib.rs:72`).
- Produces: `status_snapshot()` com `perf: Some(...)` quando há sessão de captura ativa; `None` caso contrário. Função pura `fn encoder_display_name(vendor_id: u32) -> &'static str` testável sem GPU. Janela de bitrate: struct com `fn record(&mut self, bytes: u64, now: Instant)` e `fn bps(&self, now: Instant) -> Option<u64>` (None se janela < 1s de dados).

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn encoder_name_by_vendor() {
    assert_eq!(encoder_display_name(0x10de), "NVENC (placa NVIDIA)");
    assert_eq!(encoder_display_name(0x1002), "AMF (placa AMD)");
    assert_eq!(encoder_display_name(0x8086), "QSV (placa Intel)");
    assert_eq!(encoder_display_name(0), "Software (Microsoft H.264)");
}

#[test]
fn bitrate_window_needs_a_second_of_data() {
    let mut w = BitrateWindow::new();
    let t0 = Instant::now();
    w.record(1_000_000, t0);
    assert_eq!(w.bps(t0), None);
    w.record(3_000_000, t0 + Duration::from_secs(2));
    assert_eq!(w.bps(t0 + Duration::from_secs(2)), Some(16_000_000));
}
```

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p clipaae-recorder encoder_name_by_vendor bitrate_window` (confirmar o nome do pacote do recorder no Cargo.toml antes)
Expected: FAIL

- [ ] **Step 3: Implement**

- `encoder_display_name(vendor_id)` em `encoder.rs`; o VendorId já é lido em `encoder_avg_bitrate` — guardar o nome junto da sessão do encoder.
- `BitrateWindow` (janela móvel de 5s: fila de (Instant, bytes) ou soma com expiração) alimentada no `packet_sink` a cada pacote de vídeo gravado no RingBuffer.
- Contadores de descarte sempre-ligados: promover `busy_drops`/`superseded` de `CaptureCounters` pra atomics na sessão do clipper (sobrevivem ao reinício do watchdog; zeram quando o clipper desliga/liga ou o alvo muda — mesmos pontos onde a sessão de captura é recriada por troca de alvo, **não** no restart do watchdog).
- `process_memory_bytes`: Windows via `K32GetProcessMemoryInfo` (WorkingSetSize) no processo atual; fora do Windows, `None`.
- `status_snapshot()`: com sessão ativa, monta `PerfStats` de `live_bytes()`, `max_bytes()`, `available_duration()`, nome do encoder, janela de bitrate, contadores e dimensões de saída da sessão; sem sessão, `perf: None`.

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p clipaae-recorder` e `cargo check --target x86_64-pc-windows-msvc -p clipaae-recorder` (o check Windows pega o caminho do WorkingSet)
Expected: PASS

- [ ] **Step 5: Commit**

```bash
git add apps/recorder/src/recorder.rs apps/recorder/src/screen_recording.rs apps/recorder/src/encoder.rs apps/recorder/src/packet_sink.rs
git commit -m "Recorder: PerfStats ao vivo no status (buffer, encoder, bitrate, descartes)"
```

---

### Task 3: Espelho TS do bitrate alvo e estimativas

**Files:**
- Create: `apps/ui/src/perf.ts`
- Modify: `apps/ui/tests/fixtures.ts` (status mock ganha `perf` opcional via options)
- Test: `apps/ui/tests/perf.spec.ts` (criado na Task 4; aqui só as funções puras são exercitadas via UI na Task 4 — esta task entrega as funções e o mock)

**Interfaces:**
- Consumes: `PerfStats` (shape JSON da Task 1) no tipo TS de status já existente.
- Produces: `targetBitrateBps(outW: number, outH: number, fps: number, quality: 'economy'|'balanced'|'high'): number` — espelho exato de `target_bitrate` (`crates/common/src/lib.rs:612`): base 12/20/30 Mbps, escala `(px/1920·1080·60)^0.8`, clamp 6–45 Mbps. `estimateClipBytes(bitrateBps: number, secs: number): number` = bps·secs/8. `assumedWidth(height: number): number` = round(height·16/9) par.

- [ ] **Step 1: Implement `apps/ui/src/perf.ts`**

Funções puras conforme Interfaces, sem dependência de React.

- [ ] **Step 2: Extend the fixtures mock**

Em `apps/ui/tests/fixtures.ts`, `mockDesktop(page, options)` aceita `options.perf` (objeto ou `null`); o `get_recorder_status` mockado retorna `status` com `perf: options.perf ?? null`. Sem a option, comportamento atual intacto.

- [ ] **Step 3: Build**

Run: `npm --prefix apps/ui run build`
Expected: build OK

- [ ] **Step 4: Commit**

```bash
git add apps/ui/src/perf.ts apps/ui/tests/fixtures.ts
git commit -m "UI: espelho TS do bitrate alvo e mock de perf nos testes"
```

---

### Task 4: Categoria Desempenho no SettingsModal

**Files:**
- Modify: `apps/ui/src/components/SettingsModal.tsx` (categoria nova em `categories` ~linha 535, `panelHeads`, seção nova)
- Modify: `apps/ui/src/locales-extra.ts` (chaves `settings.cat.performance`, `.desc`, `settings.perf.*` PT-BR e EN)
- Test: `apps/ui/tests/perf.spec.ts`

**Interfaces:**
- Consumes: `perf.ts` da Task 3; `getRecorderStatus` existente; draft das configurações (qualidade, fps, buffer_secs, altura, share_target_mb).
- Produces: categoria `performance` visível quando `platform.recording`; seção com linhas Recorder/Buffer/Encoder/Descartados/Estimativas/Dica; polling de 1s enquanto o modal está aberto e a categoria ativa.

- [ ] **Step 1: Write the failing tests**

```ts
test('performance tab shows live recorder numbers', async ({ page }) => {
  await mockDesktop(page, { perf: { buffer_bytes: 165_000_000, buffer_max_bytes: 536_870_912, buffer_secs_held: 58, encoder_name: 'NVENC (placa NVIDIA)', measured_bitrate_bps: 29_800_000, dropped_frames: 0, process_memory_bytes: 174_000_000, out_width: 1920, out_height: 1080 } });
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await page.getByRole('tab', { name: 'Performance', exact: true }).click();
  await expect(page.getByText(/174 MB/)).toBeVisible();
  await expect(page.getByText(/NVENC/)).toBeVisible();
  await expect(page.getByText(/29\.8 Mbps/)).toBeVisible();
});

test('without perf it shows estimates and the offline notice, no fake zeros', async ({ page }) => {
  await mockDesktop(page, { perf: null });
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await page.getByRole('tab', { name: 'Performance', exact: true }).click();
  await expect(page.getByText(/live numbers/i)).toBeVisible();
  await expect(page.getByText(/~150 MB/)).toBeVisible(); // 60s balanced 1080p60 = 20 Mbps → 150 MB
  await expect(page.getByText(/0 MB/)).toHaveCount(0); // nada de zero fingindo medição
});

test('estimates react to the draft quality', async ({ page }) => {
  await mockDesktop(page, { perf: null });
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await page.getByRole('tab', { name: 'Recording', exact: true }).click();
  // trocar qualidade pra Economy no select existente
  await page.getByRole('tab', { name: 'Performance', exact: true }).click();
  // estimativa de clip cai de ~150 MB (balanced) pra ~90 MB (economy)
});
```

(Os valores exatos saem de `targetBitrateBps`: balanced 1080p60 = 20 Mbps → 60s = 150 MB; economy = 12 Mbps → 90 MB. Usar esses.)

- [ ] **Step 2: Run tests to verify they fail**

Run: `npm --prefix apps/ui run build && npx --prefix apps/ui playwright test tests/perf.spec.ts` (conferir o comando de teste usado no repo)
Expected: FAIL (categoria não existe)

- [ ] **Step 3: Implement the category and section**

- Categoria `performance` após `capture` (só com `platform.recording`), ícone `Gauge` (lucide, já usado no arquivo? confirmar import; senão `Activity`).
- Polling: `useEffect` com `setInterval` de 1000ms chamando `getRecorderStatus` enquanto modal aberto e categoria ativa; limpa ao fechar/trocar.
- Linhas conforme a spec: Recorder total com decomposição (app = processo − buffer; se ≤ 0 ou sem processo, "—"), Buffer com barra (buffer_bytes/buffer_max_bytes), Encoder + medido (None → "—") + alvo, Descartados, Estimativas do draft (largura real se `perf`, senão `assumedWidth` com "~"), Dica.
- i18n PT-BR/EN para todas as chaves novas.

- [ ] **Step 4: Run tests to verify they pass**

Run: build + `playwright test tests/perf.spec.ts` e a suíte inteira `playwright test`
Expected: PASS (incl. settings.spec sem regressão)

- [ ] **Step 5: Commit**

```bash
git add apps/ui/src/components/SettingsModal.tsx apps/ui/src/locales-extra.ts apps/ui/tests/perf.spec.ts
git commit -m "UI: aba Desempenho com dados ao vivo do recorder"
```

---

### Task 5: Verificação final e patch

**Files:** nenhum novo.

- [ ] **Step 1: Full checks**

Run: `cargo test -p encore-common -p encore-encode`, `cargo check --target x86_64-pc-windows-msvc` nos crates tocados, `npm --prefix apps/ui run build`, suíte Playwright completa.
Expected: tudo verde.

- [ ] **Step 2: Patch incremental**

Gerar `git format-patch` dos commits da feature sobre a main do Davi (verificar aplicação limpa num worktree da main dele) e entregar com o checklist de teste: abrir Configurações → Desempenho com clipper ligado (números vivos), desligar o clipper (aviso + estimativas), trocar qualidade (estimativa muda), clipar (descartados continua 0).
