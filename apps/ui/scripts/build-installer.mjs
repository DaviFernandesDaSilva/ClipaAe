import { existsSync, readFileSync } from 'node:fs';

// TAURI_SIGNING_PRIVATE_KEY must hold the key *contents*. If it points at
// an existing file (a common .env mistake), read the file so the updater
// artifacts actually get signed instead of silently skipped.
if (
  process.env.TAURI_SIGNING_PRIVATE_KEY &&
  existsSync(process.env.TAURI_SIGNING_PRIVATE_KEY)
) {
  process.env.TAURI_SIGNING_PRIVATE_KEY = readFileSync(
    process.env.TAURI_SIGNING_PRIVATE_KEY,
    'utf8',
  );
}
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

if (process.platform !== 'win32')
  throw new Error('The ClipaAe NSIS installer must be built on Windows.');
const root = fileURLToPath(new URL('../../../', import.meta.url));
const ui = fileURLToPath(new URL('../', import.meta.url));
if (
  !existsSync(
    fileURLToPath(new URL('../../../tools/ffmpeg.exe', import.meta.url)),
  )
) {
  throw new Error('Place ffmpeg.exe in tools/ before building the installer.');
}

function run(command, args, cwd) {
  const result = spawnSync(command, args, {
    cwd,
    stdio: 'inherit',
    windowsHide: true,
    // Static CRT: tester PCs without the VC++ redistributable still run
    // the recorder and UI (no vcruntime140.dll dependency).
    env: { ...process.env, RUSTFLAGS: '-C target-feature=+crt-static' },
  });
  if (result.error) throw result.error;
  if (result.status !== 0) process.exit(result.status ?? 1);
}

run(
  'cargo',
  ['build', '--locked', '--release', '--bin', 'clipaae-recorder'],
  root,
);
run(
  process.execPath,
  [
    fileURLToPath(
      new URL('../node_modules/@tauri-apps/cli/tauri.js', import.meta.url),
    ),
    'build',
    '--ci',
    '--bundles',
    'nsis',
    '--',
    '--locked',
  ],
  ui,
);
console.log('Installer ready in target/release/bundle/nsis/');

// Signed auto-update manifest (latest.json) for the Tauri updater.
// Needs the signing key; without it the build still produces a
// manual installer, it just cannot be auto-installed by the app.
if (process.env.TAURI_SIGNING_PRIVATE_KEY) {
  run(
    process.execPath,
    [fileURLToPath(new URL('./make-latest-json.mjs', import.meta.url))],
    ui,
  );
} else {
  console.log(
    'TAURI_SIGNING_PRIVATE_KEY not set: skipping latest.json (manual install only).',
  );
}
