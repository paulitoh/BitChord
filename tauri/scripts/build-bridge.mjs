/**
 * build-bridge.mjs — bundles the Tauri init script (scripts/tauri-init.ts)
 * together with the extension lib (web/extension/lib) and the shared
 * bridge (web/shared/src) into src-tauri/scripts/bridge-init.js, which
 * Tauri injects into the main window as an initialization script.
 *
 * Pattern taken from web/desktop/scripts/build.mjs (esbuild, same defines).
 * The bridge version is read from web/extension/package.json, never
 * hard-coded, so it cannot drift from the extension's version.
 *
 * Runs automatically before every build (beforeBuildCommand in
 * tauri.conf.json) and locally with `npm run build-bridge`. The output is
 * gitignored: it is regenerated, never committed.
 */
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import path from 'node:path';
import esbuild from 'esbuild';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const forkRoot = path.resolve(root, '..');

const extensionPackage = JSON.parse(readFileSync(path.join(forkRoot, 'web', 'extension', 'package.json'), 'utf8'));
const bridgeVersion = extensionPackage.version;
if (typeof bridgeVersion !== 'string' || !bridgeVersion) {
  throw new Error('web/extension/package.json has no version; cannot define __BRIDGE_VERSION__.');
}

await esbuild.build({
  entryPoints: [path.join(root, 'scripts', 'tauri-init.ts')],
  bundle: true,
  format: 'iife',
  platform: 'browser',
  target: 'es2022',
  outfile: path.join(root, 'src-tauri', 'scripts', 'bridge-init.js'),
  alias: {
    '@bitchord/shared': path.join(forkRoot, 'web', 'shared', 'src'),
  },
  define: {
    __BRIDGE_VERSION__: JSON.stringify(bridgeVersion),
    'import.meta.env.FIREFOX': 'false',
    __DISCORD_PRESENCE__: 'true',
    // Empty on purpose: this build has no addon verification service
    // (addons.ts: AUTH_URL empty → addons that ask for auth answer
    // unauthenticated). See tauri/README.md.
    __ADDON_AUTH_URL__: '""',
  },
  logLevel: 'info',
});

console.log(`bridge-init.js built (bridge version ${bridgeVersion}).`);
