# Como lançar uma versão do ClipaAe

Este é o passo a passo padrão pra toda atualização, do hotfixzinho à
versão com feature nova. Seguindo ele, a versão sobe em todos os
lugares ao mesmo tempo e nada fica faltando.

## A regra do número (SemVer)

- **0.1.1, 0.1.2…** — hotfix e correção, sem feature nova
- **0.2.0, 0.3.0…** — feature nova (filtros de microfone, por exemplo)
- **1.0.0** — quando o ClipaAe for considerado "pronto pra valer"

Número nunca se reaproveita. Hotfix não mistura feature junto: se a
correção veio com algo novo, é `minor`, não `patch`.

## Onde a versão mora

Ninguém edita esses arquivos na mão — o script de bump cuida de todos:

| Lugar | Pra quê |
| --- | --- |
| `apps/ui/package.json` | Versão da interface; o Tauri lê daqui (o `tauri.conf.json` aponta pra cá) |
| `Cargo.toml` `[workspace.package]` | Versão Rust de todos os crates; é a que o verificador de atualização compara — se ela não subir, o app oferece a mesma atualização pra sempre |
| `Cargo.lock` | Entradas dos pacotes do workspace |
| `README.md` | Nome do `.exe` com versão |
| `docs/releases/vX.Y.Z.md` | Notas da versão (as antigas são histórico, não se mexe) |
| Tag `vX.Y.Z` + release no GitHub | É daqui que o verificador de atualização descobre versão nova |

O CI roda `scripts/check-version.mjs` e reprova se qualquer fonte
divergir — inclusive se a tag não bater com os arquivos.

## Chave de assinatura do updater (uma vez só)

O auto-update usa assinatura minisign: o app só instala atualização
assinada com a chave privada correspondente à pública do
`tauri.conf.json` (`plugins.updater.pubkey`). Gere o par uma única
vez, na tua máquina:

```powershell
cd apps/ui
npx tauri signer generate -w $env:USERPROFILE\.tauri\clipaae.key
```

Ele pede uma senha e imprime a chave pública. Cole a pública em
`plugins.updater.pubkey` no `apps/ui/src-tauri/tauri.conf.json` e
commite. **Guarde a privada e a senha fora do repo** (gerenciador de
senhas + backup): se perder, nenhuma instalação existente aceita
auto-update de novo — só instalando na mão. Nunca commite a privada.

## Passo a passo

1. **Termina a mudança** e confirma que os testes passam
   (`npm --prefix apps/ui run test:ui` e `cargo test`).
2. **Sobe a versão** (árvore do git limpa, tudo commitado):
   - Hotfix: `node scripts/bump-version.mjs patch`
   - Feature: `node scripts/bump-version.mjs minor`
3. **Escreve as notas** em `docs/releases/vX.Y.Z.md` (o script cria o
   esqueleto): o que mudou, em português, pensando em quem vai testar.
   - Adiciona a entrada da versão em `apps/ui/src/changelogs.ts`
     (bullets curtos PT/EN com ícone): é o popup "O que mudou" que o
     app mostra uma vez depois de atualizar. Sem entrada, o popup não
     aparece. Pra testar antes de publicar: com a versão nova já
     instalada, edita `%APPDATA%\ClipaAe\config.json`, seta
     `"last_seen_version": "X.Y.Z-anterior"` e reabre o app.
4. **Confere e commita**:
   - `node scripts/check-version.mjs`
   - `git diff` pra revisar, depois commit + push. Espera o CI ficar verde.
5. **Gera o instalador** (com a chave de assinatura do updater, pra
   release sair atualizável pelo próprio app):
   - `Stop-Process -Name clipaae-recorder -Force` (se o ClipaAe estiver aberto)
   - `$env:TAURI_SIGNING_PRIVATE_KEY = Get-Content $env:USERPROFILE\.tauri\clipaae.key -Raw`
   - `$env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD = "<senha da chave>"`
   - `node apps/ui/scripts/build-installer.mjs`
   - O `.exe` sai em `target/release/bundle/nsis/ClipaAe_X.Y.Z_x64-setup.exe`,
     junto com o `.sig` e o `latest.json` (manifesto do updater)
6. **Teste de instalação limpa** (o portão — só publica se passar):
   - Renomeia `%APPDATA%\ClipaAe` pra `ClipaAe-backup`
   - Instala pelo `.exe` novo: arte do instalador, tela da licença, boas-vindas
   - Sobe o `.exe` **e o `latest.json`** na release do GitHub — é o
     `latest.json` que o botão "Atualizar e reiniciar" do app lê
     (a assinatura dentro dele é conferida contra a chave pública do
     `tauri.conf.json`; sem ele o app cai pro download manual)
   - Clipa num jogo (Alt+S): aviso na tela, som, selo "Novo"
   - Fecha pra bandeja e clipa de novo
   - Restaura: apaga a pasta nova e renomeia o backup de volta
7. **Publica a release** no GitHub: tag `vX.Y.Z`, título
   `ClipaAe vX.Y.Z — <resumo curto>`, cola as notas de
   `docs/releases/vX.Y.Z.md`, anexa o `.exe` e publica.
8. **Confirma o verificador**: abre a versão anterior instalada e vê
   se o aviso "ClipaAe X.Y.Z disponível" aparece. Se aparecer, quem já
   tem o ClipaAe vai ser avisado sozinho.
9. **Avisa os testadores** quando a mudança for visível pra eles
   (hotfix silencioso não precisa de mensagem; o app avisa).

## Hotfix urgente

Mesmo fluxo, sem atalho: correção → testes → `bump patch` → notas
curtas → CI verde → instalador → teste de instalação limpa (pode ser
o smoke rápido: abre, clipa, bandeja) → release. O verificador de
atualização faz o resto.
