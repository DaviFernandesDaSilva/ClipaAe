# Release do ClipaAe em um comando: build assinado + latest.json (+ publish opcional).
#
# Uso:
#   .\scripts\release.ps1                  # builda e assina a versao atual
#   .\scripts\release.ps1 -Bump patch      # sobe a versao, commita e builda
#   .\scripts\release.ps1 -Bump patch -Publish   # tudo + gh release create
#
# A senha da chave NAO fica no repo: ela mora criptografada (DPAPI, so o teu
# usuario do Windows descriptografa) em %USERPROFILE%\.tauri\clipaae-signing-password.dpapi
# Setup unico (uma vez so):
#   Read-Host "Senha da chave" -AsSecureString | ConvertFrom-SecureString | Set-Content $env:USERPROFILE\.tauri\clipaae-signing-password.dpapi
param(
  [ValidateSet('', 'patch', 'minor', 'major')][string]$Bump = '',
  [switch]$Publish
)
$ErrorActionPreference = 'Stop'

$root = Resolve-Path (Join-Path $PSScriptRoot '..')
Set-Location $root

function Passo($msg) { Write-Host "`n== $msg" -ForegroundColor Cyan }
function Falha($msg) { Write-Host "ERRO: $msg" -ForegroundColor Red; exit 1 }

# --- Preflight: chave + senha -------------------------------------------------
$keyPath = Join-Path $env:USERPROFILE '.tauri\clipaae.key'
$passPath = Join-Path $env:USERPROFILE '.tauri\clipaae-signing-password.dpapi'
if (-not (Test-Path $keyPath)) { Falha "Chave nao encontrada em $keyPath" }
if (-not (Test-Path $passPath)) {
  Falha "Senha nao configurada. Roda uma vez: Read-Host 'Senha da chave' -AsSecureString | ConvertFrom-SecureString | Set-Content $passPath"
}
$secure = Get-Content $passPath | ConvertTo-SecureString
$plain = (New-Object PSCredential 'clipaae', $secure).GetNetworkCredential().Password
$env:TAURI_SIGNING_PRIVATE_KEY = Get-Content $keyPath -Raw
$env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD = $plain
Write-Host "Chave carregada ($($env:TAURI_SIGNING_PRIVATE_KEY.Length) chars), senha ok ($($plain.Length) chars)."

# --- Preflight: sccache acessivel (ou desliga o wrapper sem quebrar) ----------
$wrapper = $env:RUSTC_WRAPPER
if ($wrapper -and -not (Get-Command $wrapper -ErrorAction SilentlyContinue) -and -not (Test-Path $wrapper)) {
  $candidatos = @(
    "$env:USERPROFILE\.cargo\bin\sccache.exe",
    "$env:LOCALAPPDATA\Microsoft\WinGet\Links\sccache.exe"
  )
  $achado = $candidatos | Where-Object { Test-Path $_ } | Select-Object -First 1
  if ($achado) { $env:Path += ";$(Split-Path $achado)" }
  else { Remove-Item Env:RUSTC_WRAPPER; Write-Host "sccache nao achado: build sem cache nesta sessao." -ForegroundColor Yellow }
}

# --- Bump (opcional) ----------------------------------------------------------
if ($Bump) {
  Passo "Subindo versao ($Bump)"
  node scripts/bump-version.mjs $Bump --allow-dirty
  if ($LASTEXITCODE -ne 0) { Falha "bump-version falhou" }
  cargo update -w
  $ver = (Get-Content apps/ui/package.json -Raw | ConvertFrom-Json).version
  git add -A
  git commit -m "chore: release v$ver"
  git push
}

# --- Consistencia de versao (o bug do exe 0.1.5 nao se repete) ----------------
$ver = (Get-Content apps/ui/package.json -Raw | ConvertFrom-Json).version
$cargoVer = (Select-String -Path Cargo.toml -Pattern '^\s*version\s*=\s*"([^"]+)"' | Select-Object -First 1).Matches.Groups[1].Value
if ($ver -ne $cargoVer) { Falha "Versoes divergem: package.json=$ver Cargo.toml=$cargoVer. Roda o bump de novo." }
Passo "Versao $ver confirmada nos dois lugares"

# --- Build assinado -----------------------------------------------------------
Passo "Buildando instalador assinado"
Stop-Process -Name clipaae-recorder -Force -ErrorAction SilentlyContinue
Remove-Item target\release\bundle\nsis\*.sig -ErrorAction SilentlyContinue
node apps/ui/scripts/build-installer.mjs
$exe = "target\release\bundle\nsis\ClipaAe_${ver}_x64-setup.exe"
if (-not (Test-Path $exe)) { Falha "Instalador $exe nao gerado" }
# O build nem sempre assina os artefatos do updater; se o .sig nao veio,
# assina na mao (caminho provado) e gera o latest.json.
if (-not (Test-Path "$exe.sig")) {
  Passo "Assinando o instalador"
  Push-Location apps\ui
  npx tauri signer sign --app-version $ver "..\..\$exe"
  Pop-Location
  if (-not (Test-Path "$exe.sig")) { Falha "Assinatura $exe.sig nao gerada" }
  node apps/ui/scripts/make-latest-json.mjs
}
$sigLen = (Get-Content target\release\bundle\nsis\latest.json -Raw | ConvertFrom-Json).platforms.'windows-x86_64'.signature.Length
if ($sigLen -lt 100) { Falha "latest.json sem assinatura valida (len=$sigLen)" }
Passo "Instalador pronto e assinado (assinatura $sigLen chars): $exe"

# --- Publish (opcional) -------------------------------------------------------
if ($Publish) {
  Passo "Publicando release v$ver"
  $notes = "docs/releases/v$ver.md"
  if (-not (Test-Path $notes)) { Falha "Notas $notes nao existem" }
  gh release create "v$ver" $exe target\release\bundle\nsis\latest.json --title "ClipaAe v$ver" --notes-file $notes
  if ($LASTEXITCODE -ne 0) { Falha "gh release create falhou" }
  Passo "Release v$ver publicada"
} else {
  Write-Host "`nPra publicar: .\scripts\release.ps1 -Publish" -ForegroundColor Green
}
