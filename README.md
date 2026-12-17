# ClipaAe

Gravador de clips e replays para jogos, com captura multi-trilha de áudio
(jogo, chat e microfone separados), biblioteca de clips com editor e
notificação com som quando um clip salva — pra você clipar sem sair do jogo
e ter certeza de que funcionou.

O ClipaAe é um fork brasileiro do [Encore](https://github.com/yancelic/Encore),
criado por [yancelic](https://github.com/yancelic). Todo o crédito da base
(arquitetura, captura WGC/Media Foundation, biblioteca e editor) é dele e
dos contribuidores do Encore. Este fork mantém a licença **GPL-3.0** e o
código aberto, como a licença pede.

## O que o ClipaAe adiciona

- **Notificação de clip salvo** — toast do Windows + som de confirmação
  quando um clip ou gravação termina de salvar (inclusive quando falha).
- **Sons de confirmação selecionáveis** — Clássico, Clique, Sininhos, Sino,
  Grave ou nenhum, com preview nas configurações.
- **Interface em PT-BR** (com seletor de idioma) e **cor de destaque**
  personalizável.

## Instalação (Windows)

Baixe o instalador mais recente em
[Releases](https://github.com/DaviFernandesDaSilva/ClipaAe/releases) e
execute `ClipaAe_0.1.0_x64-setup.exe`. Como o instalador ainda não tem
assinatura digital, o Windows pode mostrar o aviso do SmartScreen
("O Windows protegeu seu PC") — clique em **Mais informações** →
**Executar assim mesmo**. A instalação é só pro seu usuário, sem pedir
administrador.

## Como usar

- **Alt+S** salva um clip dos últimos segundos (buffer configurável).
- **Ctrl+Alt+R** inicia/para uma gravação completa da tela.
- Feche a janela à vontade: o ClipaAe continua na bandeja do sistema,
  gravando e avisando quando clipar.

## Build (Windows)

Pré-requisitos: Rust (toolchain MSVC), Node.js, Visual Studio Build Tools
com o workload C++ e `tools/ffmpeg.exe` presente.

```powershell
npm --prefix apps/ui ci
npm --prefix apps/ui run build:installer
```

O instalador NSIS sai em `target/release/bundle/nsis/ClipaAe_0.1.0_x64-setup.exe`.

Para desenvolver:

```powershell
cargo build --release --bin clipaae-recorder
npm --prefix apps/ui run tauri dev
```

## Feedback

Sugestões e bugs: no app, em **Configurações → Suporte**, os botões
**Enviar sugestão** e **Reportar problema** abrem o WhatsApp do
desenvolvedor com a mensagem pronta. Pra bug, conta o que você fez, o
jogo e a versão do Windows — e anexa o diagnóstico: em
**Configurações → Suporte → Exportar logs de diagnóstico**, o app gera
um `.zip` com versão, configurações e logs (sem os seus clips), pronto
pra enviar.

## Créditos e licença

- Base: [Encore](https://github.com/yancelic/Encore) © yancelic e
  contribuidores — obrigado por abrir o código.
- Sons de confirmação: acervo pessoal do mantenedor e
  [Mixkit](https://mixkit.co/free-sound-effects/) (licença livre).
- Licença: [GPL-3.0](LICENSE), a mesma do projeto original. Modificações
  deste fork estão marcadas no histórico de commits.
