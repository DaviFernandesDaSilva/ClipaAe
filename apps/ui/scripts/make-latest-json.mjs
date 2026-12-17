// Generate latest.json for the Tauri updater from the NSIS bundle.
//
// The updater plugin reads this file from the GitHub release
// (releases/latest/download/latest.json), verifies the minisign
// signature in `signature` against the pubkey in tauri.conf.json,
// downloads `url` and installs it silently.
//
// Run after `tauri build` with the signing key available
// (TAURI_SIGNING_PRIVATE_KEY). Upload the generated latest.json to
// the GitHub release next to the installer.
import { existsSync, readFileSync, writeFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

const root = fileURLToPath(new URL('../../../', import.meta.url));
const pkg = JSON.parse(
  readFileSync(fileURLToPath(new URL('../package.json', import.meta.url)), 'utf8'),
);
const version = pkg.version;
const installer = `ClipaAe_${version}_x64-setup.exe`;
const bundleDir = `${root}target/release/bundle/nsis/`;
const sigPath = `${bundleDir}${installer}.sig`;

if (!existsSync(sigPath)) {
  throw new Error(
    `Missing ${sigPath}. Build with TAURI_SIGNING_PRIVATE_KEY set so ` +
      'the updater artifacts are signed (bundle.createUpdaterArtifacts).',
  );
}
const signature = readFileSync(sigPath, 'utf8').trim();
const notesPath = `${root}docs/releases/v${version}.md`;
const notes = existsSync(notesPath) ? readFileSync(notesPath, 'utf8').trim() : '';

const manifest = {
  version,
  notes,
  pub_date: new Date().toISOString(),
  platforms: {
    'windows-x86_64': {
      signature,
      url: `https://github.com/DaviFernandesDaSilva/ClipaAe/releases/download/v${version}/${installer}`,
    },
  },
};

const out = `${bundleDir}latest.json`;
writeFileSync(out, `${JSON.stringify(manifest, null, 2)}\n`);
console.log(`Updater manifest ready: ${out}`);
console.log('Upload latest.json to the GitHub release next to the installer.');
