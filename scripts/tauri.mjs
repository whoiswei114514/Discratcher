#!/usr/bin/env node
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');

function defaultCargoTargetDir() {
  if (process.platform === 'darwin') {
    return path.join(os.homedir(), 'Library', 'Caches', 'discratcher', 'cargo-target');
  }
  if (process.platform === 'win32') {
    return path.join(
      process.env.LOCALAPPDATA || path.join(os.homedir(), 'AppData', 'Local'),
      'discratcher',
      'cargo-target',
    );
  }
  return path.join(
    process.env.XDG_CACHE_HOME || path.join(os.homedir(), '.cache'),
    'discratcher',
    'cargo-target',
  );
}

function cleanAppleDoubleFiles(dir) {
  let entries;
  try {
    entries = fs.readdirSync(dir, { withFileTypes: true });
  } catch {
    return;
  }
  for (const entry of entries) {
    const fullPath = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      cleanAppleDoubleFiles(fullPath);
    } else if (entry.isFile() && entry.name.startsWith('._')) {
      try {
        fs.unlinkSync(fullPath);
      } catch {
        // Ignore individual deletion failures.
      }
    }
  }
}

const env = { ...process.env };

// A project with a `target` of its own builds there, as plain cargo does. Otherwise outside it, for
// one on a volume (exFAT, a share) where macOS's `._` files break the build.
if (!env.CARGO_TARGET_DIR && !process.env.CI && !fs.existsSync(path.join(root, 'target'))) {
  env.CARGO_TARGET_DIR = defaultCargoTargetDir();
  try {
    fs.mkdirSync(env.CARGO_TARGET_DIR, { recursive: true });
  } catch {
    // Let cargo/tauri report any real failure.
  }
}

if (process.platform === 'darwin') {
  cleanAppleDoubleFiles(path.join(root, 'src-tauri'));
}

const isWindows = process.platform === 'win32';
const localBin = path.join(root, 'node_modules', '.bin', isWindows ? 'tauri.cmd' : 'tauri');
const command = fs.existsSync(localBin) ? localBin : 'tauri';

const result = spawnSync(command, process.argv.slice(2), {
  stdio: 'inherit',
  env,
  shell: isWindows,
});

if (result.error) {
  console.error(result.error.message);
  process.exit(1);
}

if (result.signal) {
  try {
    process.kill(process.pid, result.signal);
  } catch {
    process.exit(1);
  }
} else {
  process.exit(result.status ?? 1);
}
