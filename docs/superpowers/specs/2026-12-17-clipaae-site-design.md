# ClipaAe — site de apresentação (design)

Data: 2026-12-17. Status: aguardando aprovação do Davi.

## Intenção

Uma landing page pública do ClipaAe para apresentar o app e levar ao
download da release mais nova. É o link que o Davi compartilha com
testadores e interessados, no lugar do link cru do GitHub.

## Objetivos

- Explicar em segundos o que o ClipaAe faz (clipar replay com um
  atalho, aviso na tela, leve, grátis, sem conta).
- Botão de download que sempre aponta para o instalador da release
  mais recente, sem precisar editar o site a cada versão.
- Mesmo visual do software: identidade escura do ícone/instalador
  (fundo quase preto, vermelho `#c20114`), fontes Manrope e Barlow
  Condensed (as mesmas do app).
- Usar imagens reais já existentes (screenshot da biblioteca do
  README, capturas de configurações/onboarding e do instalador).
  Imagens que o Davi enviar depois substituem as atuais sem mudar o
  layout.

## Não-objetivos (v1)

- Sem blog, sem página de changelog própria (a release do GitHub já
  cumpre esse papel), sem formulário.
- Sem versão em inglês na v1 (PT-BR primeiro; EN é evolução futura).
- Sem analytics na v1.
- Sem domínio próprio na v1 (`clipaae.vercel.app`).

## Abordagens consideradas

1. **Página estática em `site/` + Vercel (escolhida pelo Davi)** —
   HTML/CSS/JS puro, sem build; versionada no mesmo repo; Vercel
   serve a pasta `site/` como raiz. Carrega instantâneo e o deploy
   acompanha o push.
2. **GitHub Pages** — grátis, mas a pasta `docs/` já tem outro uso;
   exigiria branch ou Action extra.
3. **SvelteKit (como o MFL Radio)** — funciona, mas adiciona build e
   manutenção desnecessários para uma landing page.

## Design

Página única, responsiva, tema escuro da identidade do app:

- **Tokens**: fundo onyx `#0c120c` (e variações), destaque
  `#c20114`, texto `#ecebf3`; títulos em Barlow Condensed, corpo em
  Manrope (fontes copiadas de `apps/ui/src/assets/fonts/`).
- **Topo/hero**: ícone + "ClipaAe!" + slogan "Seus clips, do seu
  jeito"; frase curta de valor; botão **Baixar grátis**; selos
  "Windows • Grátis • Código aberto"; screenshot da biblioteca em
  moldura simples.
- **Download inteligente**: JS consulta a API pública do GitHub
  (`releases/latest`) e aponta o botão para o asset
  `ClipaAe_*_x64-setup.exe` da release mais nova, exibindo a versão
  (ex.: "v0.1.0 • 93 MB"). Se a API falhar, o botão cai para a
  página de releases. Sem chave, sem backend.
- **Recursos** (grade de 6): Alt+S salva os últimos segundos; aviso
  na tela com miniatura e som; áudio em faixas separadas (jogo,
  chat, microfone); editor de cortes com compartilhar pro Ctrl+V;
  leve em Rust + Tauri (~7 MB de RAM no gravador); PT-BR e cor de
  destaque personalizável.
- **Galeria**: capturas reais — biblioteca, configurações de clip
  (presets de qualidade), onboarding e instalador.
- **Como funciona**: 3 passos (baixa e instala; entra no jogo;
  aperta Alt+S).
- **Requisitos e FAQ**: Windows 10 2004+/11 64 bits; aviso do
  SmartScreen explicado (sem assinatura digital ainda); onde ficam
  os clips; como mandar feedback.
- **Rodapé**: botão de feedback no WhatsApp (mesmo número público do
  app), link do GitHub, "fork do Encore (GPL-3.0)" com crédito, e
  "feito por Davi Fernandes da Silva".
- **Metadados**: título, descrição e Open Graph usando a imagem de
  social preview já existente.

## Estrutura

- `site/index.html`, `site/styles.css`, `site/main.js`
- `site/assets/` — imagens (cópias otimizadas das existentes) e
  fontes.
- Sem dependências, sem build. `vercel.json` mínimo apenas se
  necessário (a Vercel detecta site estático sozinha; o Root
  Directory do projeto aponta para `site/`).

## Publicação

1. Patch com a pasta `site/` entra na `main` (push do Davi).
2. Davi cria o projeto na Vercel pelo painel (Import do repo
   ClipaAe, Root Directory `site`, framework "Other"), gerando
   `clipaae.vercel.app`. Muse não recebe acesso à conta Vercel.
3. Deploy automático a cada push que tocar `site/`.

## Verificação

- Abrir a página localmente (arquivo ou servidor estático) e
  conferir layout em desktop e mobile, botão de download resolvendo
  para o asset da v0.1.0, e imagens carregando.
- Conferir o link publicado após o primeiro deploy.
