# ClipaAe

[![Release](https://img.shields.io/github/v/release/DaviFernandesDaSilva/ClipaAe?color=c20114)](https://github.com/DaviFernandesDaSilva/ClipaAe/releases/latest)
[![Downloads](https://img.shields.io/github/downloads/DaviFernandesDaSilva/ClipaAe/total?color=c20114)](https://github.com/DaviFernandesDaSilva/ClipaAe/releases)
[![Licença GPL-3.0](https://img.shields.io/badge/licen%C3%A7a-GPL--3.0-c20114)](LICENSE)
[![Site](https://img.shields.io/badge/site-clipaae.vercel.app-c20114)](https://clipaae.vercel.app)
[![Listed on Rustyard](https://rustyard.store/badge.svg)](https://rustyard.store/apps/clipaae/)

**Gravador de clips em Rust: apertou, clipou.**

O ClipaAe guarda os últimos segundos do teu jogo num buffer de replay e
salva o clip quando tu aperta um atalho — com codificação na GPU, aviso
na tela com a miniatura do clip e um editor pra cortar e mandar pro
Ctrl+V. Sem conta, sem nuvem, sem Electron: os clips ficam no teu PC.

🌐 **Site e download:** https://clipaae.vercel.app

![Biblioteca do ClipaAe](docs/assets/biblioteca.png)

## Sumário

- [Começando](#começando)
- [Desempenho](#desempenho)
- [Recursos](#recursos)
- [Configuração](#configuração)
- [Problemas comuns](#problemas-comuns)
- [Como foi feito](#como-foi-feito)
- [Build (Windows)](#build-windows)
- [Contribuindo](#contribuindo)
- [Contato](#contato)
- [Créditos e licença](#créditos-e-licença)

## Começando

1. Baixe o instalador mais recente em
   [Releases](https://github.com/DaviFernandesDaSilva/ClipaAe/releases)
   ou pelo [site](https://clipaae.vercel.app).
2. Execute `ClipaAe_0.2.2_x64-setup.exe`. Como o instalador ainda não
   tem assinatura digital, o Windows pode mostrar o aviso do SmartScreen
   ("O Windows protegeu seu PC") — clique em **Mais informações** →
   **Executar assim mesmo**.
3. Abra o ClipaAe e siga as boas-vindas (4 passos rápidos: pasta dos
   clips, atalho, microfone e permissões).
4. Entre no jogo e aperte **Alt+S**: o clip dos últimos segundos salva
   com aviso na tela e som de confirmação.

A instalação é só pro seu usuário, sem pedir administrador. Atualizar é
instalar a versão nova por cima — clips e configurações são mantidos.

**Requisitos:** Windows 10 (2004+) ou Windows 11, 64 bits, e uma GPU
com encoder de hardware (AMD, NVIDIA ou Intel).

## Desempenho

- **App de 6–10 MB** — o processo do ClipaAe em si usa só isso de RAM.
- **Buffer sob teu controle** — a memória gravando é o buffer de replay:
  proporcional aos segundos e à qualidade que tu configurar, com teto
  fixo de 512 MB. Em 1080p60 na qualidade mais alta, fica na casa de
  **165 MB** (medido no PC do desenvolvedor e de testadores).
- **Codificação na GPU** — NVENC (NVIDIA), AMF (AMD) ou Quick Sync
  (Intel): a CPU fica livre pro jogo.
- **Rust nativo + Tauri** — sem Chromium embutido, sem coletor de lixo
  pausando no meio da partida.

Pra comparar (RAM gravando em 1080p60, benchmarks de terceiros de
dez/2026): Medal mede ~1,3 GB somando os processos de fundo, Outplayed
+ Overwolf ~2,0 GB, NVIDIA Instant Replay 150–350 MB reportados (só
GeForce) e AMD ReLive 300–500 MB (só Radeon). O ClipaAe fica em
**~175 MB no total**, em qualquer GPU. O buffer custa bitrate × segundos
pra todo mundo — a diferença é o peso do app em volta dele.

## Recursos

- **Buffer de replay + gravação de tela** — Alt+S clipa os últimos
  segundos; Alt+Shift+S grava a tela inteira.
- **Áudio em faixas separadas** — jogo, chat e microfone em trilhas
  próprias (AAC 192 kbps por faixa), pra mixar depois como quiser.
- **Presets de qualidade** — Econômica, Equilibrada e Alta, com bitrate
  que escala por resolução/FPS e tamanhos previsíveis (~75 MB por clip
  de 30s em 1080p60 no Equilibrada).
- **Aviso na tela por cima do jogo** — painel discreto com a miniatura
  do clip (que nunca entra na gravação), posição e duração
  configuráveis, mais toast do Windows e sons de confirmação
  selecionáveis (Clássico, Clique, Sininhos, Sino, Grave ou nenhum).
- **Biblioteca completa** — busca, tags, favoritos, selo "Novo" em clips
  recém-salvos, exclusão em lote e editor com corte, montagem e
  **compartilhar pro Ctrl+V** (cola direto no Discord/WhatsApp).
- **Nome de arquivo configurável** — padrão
  `ClipaAe_{jogo}_{hora}_{minuto}_{dia}_{mes}_{ano}`, com prévia ao vivo.
- **Cores fiéis** — captura e exportação em BT.709 com metadados de cor
  corretos, sem deslocamento de contraste ou saturação.
- **Interface em PT-BR** (com seletor de idioma), cor de destaque
  personalizável e configurações organizadas por categoria.
- **Verificação de atualizações** — o app avisa quando sai uma versão
  nova aqui no GitHub e abre o download do instalador.
- **Diagnóstico pra suporte** — exportação de um .zip com logs e
  informações do sistema (veja [Contato](#contato)).

## Configuração

Tudo fica em **Configurações**, organizado por categoria. As opções que
mais importam:

| Opção | Onde | O que faz |
| --- | --- | --- |
| Atalho de clip | Clip | Tecla que salva o clip (padrão: Alt+S) |
| Duração do buffer | Clip | Quantos segundos o replay guarda (padrão: 60s) |
| Qualidade de vídeo | Clip | Econômica / Equilibrada / Alta — define o bitrate e o tamanho dos clips |
| Resolução e FPS | Clip | Altura do vídeo (nativa, 1080p, 720p…) e 30/45/60/120 FPS |
| Nome do arquivo | Clip | Padrão com `{jogo}`, `{hora}`, `{dia}` etc., com prévia ao vivo |
| Som de confirmação | Notificações | Clássico, Clique, Sininhos, Sino, Grave ou nenhum |
| Aviso na tela | Notificações | Posição, duração e miniatura do aviso de clip salvo |
| Pasta dos clips | Biblioteca | Onde os arquivos são salvos (padrão: `Vídeos\ClipaAe`) |
| Iniciar com o Windows | Inicialização | Sobe o gravador junto com o sistema |

## Problemas comuns

- **"O Windows protegeu seu PC" na instalação** — é o SmartScreen
  avisando que o instalador não tem assinatura digital. Clique em
  **Mais informações** → **Executar assim mesmo**.
- **Apertei o atalho e não clipou** — confira se o ClipaAe está rodando
  (ícone na bandeja do sistema) e se o jogo está na lista em
  **Configurações → Captura e jogos**. Se o clip falhar, o app toca um
  som grave de erro.
- **O aviso na tela não aparece no jogo** — em fullscreen exclusivo
  alguns jogos não aceitam sobreposição sem injeção (que o ClipaAe não
  faz, por segurança com anticheat). O som e o toast do Windows
  continuam funcionando; ou jogue em janela sem bordas.
- **Clips muito grandes** — troque o preset pra Equilibrada ou
  Econômica em **Configurações → Clip → Qualidade de vídeo**. O tamanho
  é bitrate × segundos: buffer mais curto também ajuda.
- **Quero reportar um bug** — exporte o diagnóstico em
  **Configurações → Suporte → Exportar logs de diagnóstico** e mande o
  .zip junto com a descrição (veja [Contato](#contato)).

## Como foi feito

O ClipaAe é um fork do [Encore](https://github.com/yancelic/Encore)
(gravador open source em Rust + Tauri 2), rebatizado e expandido com
notificações, presets de qualidade, PT-BR e o restante dos recursos
acima. A captura usa Windows Graphics Capture e os encoders de hardware
via Media Foundation (NVENC/AMF/Quick Sync); o FFmpeg embutido cuida de
miniaturas, exportações e da mixagem de áudio. A interface é
React + TypeScript sobre o WebView do sistema — por isso o app fica em
6–10 MB em vez de carregar um navegador inteiro.

## Build (Windows)

Pré-requisitos: Rust (toolchain MSVC), Node.js, Visual Studio Build
Tools com o workload C++ e `tools/ffmpeg.exe` presente.

```powershell
npm --prefix apps/ui ci
npm --prefix apps/ui run build:installer
```

O instalador NSIS sai em
`target/release/bundle/nsis/ClipaAe_0.2.2_x64-setup.exe`.

Para desenvolver:

```powershell
cargo build --release --bin clipaae-recorder
npm --prefix apps/ui run tauri dev
```

## Contribuindo

- **Bugs e ideias**: abra uma [issue](https://github.com/DaviFernandesDaSilva/ClipaAe/issues)
  (tem templates em PT-BR) ou chame no WhatsApp — o que funcionar
  melhor pra ti.
- **Código**: forks e pull requests são bem-vindos. Rode os testes
  antes de enviar (`cargo test` nos crates e `npm --prefix apps/ui test`).
- **Traduções**: a interface usa arquivos de idioma em
  `apps/ui/src/locales*.ts` — correções de texto são PRs fáceis e muito
  bem-vindos.

## Contato

- **WhatsApp** (suporte e sugestões): os botões em
  **Configurações → Suporte** abrem a conversa com o desenvolvedor já
  com a mensagem pronta.
- **GitHub**: [issues](https://github.com/DaviFernandesDaSilva/ClipaAe/issues)
  pra bugs com diagnóstico anexado.
- **Site**: https://clipaae.vercel.app

## Créditos e licença

- Base: [Encore](https://github.com/yancelic/Encore) © yancelic e
  contribuidores — obrigado por abrir o código.
- Sons de confirmação: acervo pessoal do mantenedor e
  [Mixkit](https://mixkit.co/free-sound-effects/) (licença livre).
- Licença: [GPL-3.0](LICENSE), a mesma do projeto original. Modificações
  deste fork estão marcadas no histórico de commits. Permissões adicionais
  (plugins/pacotes de jogos e assets originais) em
  [LICENSE-EXCEPTIONS.md](LICENSE-EXCEPTIONS.md).
