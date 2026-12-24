// Serves the motion preview (apps/web/ui-motion.html) on its own port, on
// fixtures alone: no gateway and no proxy to one, so nothing a real Tendly
// holds is read or touched. Ctrl-C, or `kill` with the PID it prints, ends it.
//   node tests/e2e/motion-preview.mjs [port]
import { realpathSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { pathToFileURL } from 'node:url';

export async function startPreview({ root = resolve(import.meta.dirname, '../../apps/web'), port = 0 } = {}) {
  root = realpathSync(root);
  // The web app's own Vite; the plugin has no entry `require.resolve` would find.
  const load = path => import(pathToFileURL(join(root, 'node_modules', path)).href);
  const [{ createServer }, { default: vue }] = [await load('vite/dist/node/index.js'), await load('@vitejs/plugin-vue/dist/index.mjs')];
  const server = await createServer({
    // Not vite.config.ts: that one sends /api to the gateway on this machine.
    configFile: false, root, plugins: [vue()], logLevel: 'error', cacheDir: join(root, 'node_modules/.vite-motion'),
    server: { host: '127.0.0.1', port, strictPort: port !== 0, hmr: false, fs: { allow: [root, resolve(import.meta.dirname, '../..')] } },
  });
  await server.listen();
  return { base: `http://127.0.0.1:${server.httpServer.address().port}`, close: () => server.close() };
}

if (process.argv[1] === import.meta.filename) {
  const { base } = await startPreview({ port: Number(process.argv[2] ?? 5199) });
  console.log(`${base}/ui-motion.html  (PID ${process.pid}; Ctrl-C ends it)`);
}
