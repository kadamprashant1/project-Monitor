import path from 'node:path';
import fs from 'node:fs';
import { fileURLToPath } from 'node:url';
import { packager } from '@electron/packager';

const here = path.dirname(fileURLToPath(import.meta.url));
const desktopDir = path.resolve(here, '..');
const repoRoot = path.resolve(desktopDir, '..');
const hostDir = path.join(repoRoot, 'dist');
const outDir = path.join(desktopDir, 'release');
const hostExe = path.join(hostDir, 'project-monitor.exe');
const icon = path.join(desktopDir, 'assets', 'icon.ico');

if (!fs.existsSync(hostExe)) {
  console.error(`Host binary not found: ${hostExe}\nRun the Rust build first and copy it to dist/.`);
  process.exit(1);
}

console.log('Packaging Project Monitor desktop app...');
console.log(`  host runtime : ${hostDir}`);
console.log(`  output       : ${outDir}`);

const appPaths = await packager({
  dir: desktopDir,
  name: 'Project Monitor',
  executableName: 'Project Monitor',
  platform: 'win32',
  arch: 'x64',
  out: outDir,
  overwrite: true,
  asar: true,
  prune: true,
  icon,
  appCopyright: 'Copyright (c) 2026 Prashant Kadam',
  appVersion: '0.1.0',
  extraResource: [hostDir],
  ignore: [
    /^\/release($|\/)/,
    /^\/scripts($|\/)/,
    /^\/assets\/make_icon\.py$/,
    /^\/assets\/icon-512\.png$/,
    /^\/electron-dev.*\.log$/,
    /^\/electron-shot.*\.png$/,
    /^\/npm-install\.log$/,
    /^\/electron-install\.log$/,
    /^\/packager-install\.log$/,
  ],
});

for (const appPath of appPaths) {
  console.log(`Built: ${appPath}`);
  console.log(`Launch: ${path.join(appPath, 'Project Monitor.exe')}`);
}
