#!/usr/bin/env node
// Sobe a versão do ClipaAe em TODOS os lugares de uma vez.
//
// Uso:
//   node scripts/bump-version.mjs patch        (0.1.0 -> 0.1.1, hotfix)
//   node scripts/bump-version.mjs minor        (0.1.0 -> 0.2.0, feature)
//   node scripts/bump-version.mjs major        (0.1.0 -> 1.0.0)
//   node scripts/bump-version.mjs 0.1.1        (número explícito)
//
// O que ele atualiza:
//   - apps/ui/package.json           (o Tauri lê a versão daqui)
//   - Cargo.toml [workspace.package] (versão que o verificador de
//                                     atualização compara)
//   - Cargo.lock                     (entradas dos pacotes do workspace)
//   - README.md                      (nome do .exe com versão)
//   - docs/releases/vX.Y.Z.md        (cria o esqueleto das notas)
//
// Ele NÃO commita nada: mostra o resumo pra tu revisar o diff, escrever
// as notas e commitar. Ver docs/RELEASE.md pro passo a passo completo.

import { execSync } from 'node:child_process';
import { existsSync, readFileSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const read = (path) => readFileSync(join(root, path), 'utf8');
const write = (path, content) => writeFileSync(join(root, path), content);

const arg = process.argv[2];
const allowDirty = process.argv.includes('--allow-dirty');
if (!arg) {
  console.error('Uso: node scripts/bump-version.mjs <patch|minor|major|x.y.z>');
  process.exit(1);
}

const parse = (v) => {
  const m = /^(\d+)\.(\d+)\.(\d+)$/.exec(v);
  if (!m) throw new Error(`Versão inválida: ${v} (esperado x.y.z)`);
  return m.slice(1).map(Number);
};
const format = ([a, b, c]) => `${a}.${b}.${c}`;
const compare = (a, b) => {
  for (let i = 0; i < 3; i++) if (a[i] !== b[i]) return a[i] - b[i];
  return 0;
};

const current = parse(JSON.parse(read('apps/ui/package.json')).version);
let next;
if (arg === 'patch') next = [current[0], current[1], current[2] + 1];
else if (arg === 'minor') next = [current[0], current[1] + 1, 0];
else if (arg === 'major') next = [current[0] + 1, 0, 0];
else next = parse(arg);

if (compare(next, current) <= 0) {
  console.error(`A nova versão (${format(next)}) precisa ser maior que a atual (${format(current)}).`);
  process.exit(1);
}

if (!allowDirty) {
  const dirty = execSync('git status --porcelain --untracked-files=no', { cwd: root, encoding: 'utf8' }).trim();
  if (dirty) {
    console.error('Tem alterações não commitadas. Commita ou guarda elas antes do bump (ou usa --allow-dirty):');
    console.error(dirty);
    process.exit(1);
  }
}

const oldV = format(current);
const newV = format(next);
const changed = [];

function replaceInFile(path, replacer) {
  const before = read(path);
  const after = replacer(before);
  if (after !== before) {
    write(path, after);
    changed.push(path);
  }
  return after;
}

// 1. package.json (o Tauri lê a versão daqui via tauri.conf.json)
replaceInFile('apps/ui/package.json', (text) =>
  text.replace(`"version": "${oldV}"`, `"version": "${newV}"`));

// 2. Cargo.toml: versão do workspace (todos os crates herdam)
replaceInFile('Cargo.toml', (text) => {
  const [head, tail] = text.split('[workspace.package]');
  return `${head}[workspace.package]${tail.replace(`version = "${oldV}"`, `version = "${newV}"`)}`;
});

// 3. Cargo.lock: entradas dos pacotes do workspace
if (existsSync(join(root, 'Cargo.lock'))) {
  const members = ['encore-common', 'encore-encode', 'encore-clipstore', 'encore-editor', 'clipaae-recorder', 'clipaae-ui'];
  replaceInFile('Cargo.lock', (text) =>
    members.reduce(
      (acc, name) => acc.replace(new RegExp(`(name = "${name}"\\nversion = ")${oldV.replaceAll('.', '\\.')}(")`), `$1${newV}$2`),
      text,
    ));
}

// 4. README: nome do instalador com versão
replaceInFile('README.md', (text) => text.replaceAll(`ClipaAe_${oldV}_x64-setup.exe`, `ClipaAe_${newV}_x64-setup.exe`));

// 5. Notas da release: esqueleto pra preencher
const notesPath = `docs/releases/v${newV}.md`;
if (!existsSync(join(root, notesPath))) {
  write(notesPath, `# ClipaAe v${newV}

## Novidades

-

## Correções

-

## Instalação

1. Baixe \`ClipaAe_${newV}_x64-setup.exe\` e execute.
2. Se o Windows mostrar o aviso do SmartScreen (instalador ainda sem
   assinatura digital), clique em "Mais informações" e depois em
   "Executar assim mesmo".
3. Seus clips e configurações são mantidos ao atualizar.

Requer Windows 10 (2004+) ou Windows 11, 64 bits.
`);
  changed.push(notesPath);
}

console.log(`Versão: ${oldV} -> ${newV}`);
console.log('Arquivos atualizados:');
for (const path of changed) console.log(`  - ${path}`);
console.log('\nPróximos passos (docs/RELEASE.md):');
console.log(`  1. Escrever as notas em ${notesPath}`);
console.log('  2. node scripts/check-version.mjs');
console.log('  3. Commitar e dar push (CI verde)');
console.log('  4. Gerar o instalador e fazer o teste de instalação limpa');
console.log(`  5. Criar a release v${newV} no GitHub com o .exe anexado`);
