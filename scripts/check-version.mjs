#!/usr/bin/env node
// Verifica se todas as fontes de versão do ClipaAe concordam entre si.
// Roda no CI: se alguém esquecer um lugar no bump, o CI reprova antes
// de virar release quebrada. Em push de tag vX.Y.Z, a tag também precisa
// bater com a versão dos arquivos.
//
// Fontes:
//   - apps/ui/package.json          (versão da interface; o Tauri lê daqui)
//   - Cargo.toml [workspace.package] (versão Rust; é a que o verificador
//                                     de atualização compara)
//   - apps/ui/src-tauri/tauri.conf.json (aponta pro package.json ou literal)

import { readFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const read = (path) => readFileSync(join(root, path), 'utf8');

function packageJsonVersion() {
  return JSON.parse(read('apps/ui/package.json')).version;
}

function cargoWorkspaceVersion() {
  const toml = read('Cargo.toml');
  const section = toml.split('[workspace.package]')[1];
  const match = section?.match(/^version\s*=\s*"([^"]+)"/m);
  if (!match) throw new Error('Não achei a versão em [workspace.package] do Cargo.toml');
  return match[1];
}

function tauriVersion() {
  const confPath = 'apps/ui/src-tauri/tauri.conf.json';
  const conf = JSON.parse(read(confPath));
  if (typeof conf.version === 'string' && conf.version.endsWith('package.json')) {
    const pkgPath = resolve(root, dirname(confPath), conf.version);
    return JSON.parse(readFileSync(pkgPath, 'utf8')).version;
  }
  return conf.version;
}

const versions = {
  'apps/ui/package.json': packageJsonVersion(),
  'Cargo.toml (workspace)': cargoWorkspaceVersion(),
  'tauri.conf.json': tauriVersion(),
};

const unique = [...new Set(Object.values(versions))];
let ok = unique.length === 1;

const tagArg = process.argv.find((arg) => arg.startsWith('--tag='))?.slice('--tag='.length);
const tag = tagArg ?? (process.env.GITHUB_REF_TYPE === 'tag' ? process.env.GITHUB_REF_NAME : null);
if (tag) {
  const tagVersion = tag.replace(/^v/, '');
  versions[`tag ${tag}`] = tagVersion;
  if (tagVersion !== unique[0]) ok = false;
}

for (const [source, version] of Object.entries(versions)) {
  console.log(`${source}: ${version}`);
}

if (!ok) {
  console.error('\nVersões divergindo! Rode: node scripts/bump-version.mjs <patch|minor|major|x.y.z>');
  process.exit(1);
}

console.log(`\nVersão consistente: ${unique[0]}`);
