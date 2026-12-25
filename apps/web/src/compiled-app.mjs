import { execFile } from "node:child_process";
import { mkdtemp, rm } from "node:fs/promises";
import { fileURLToPath, pathToFileURL } from "node:url";
import { join } from "node:path";
import { promisify } from "node:util";

/**
 * The whole app compiled for tests that run its real root component. That is
 * some 450 modules, too much for every such file to compile again beside
 * others doing the same: `pnpm test` compiles it once, before any test
 * (test-setup.mjs), and they share the result. A file run by itself compiles
 * its own.
 *
 * Each compile goes to a new directory that is removed with the run, so no
 * test can read what an earlier source said.
 */

const root = fileURLToPath(new URL("../", import.meta.url));
/** Where this run's shared copy is, told by test-setup.mjs to every test file. */
export const SHARED = "TENDLY_TEST_COMPILED_APP";

/** What a test may load, by its path under src/. They share one instance of every module, as in the page. */
const ENTRIES = [
  "App.vue",
  "components/Canvas.vue",
  "features/ChatSessionPane.vue",
  "features/CreateSessionDialog.vue",
  "features/OrchestratorPane.vue",
  "features/SessionPane.vue",
  "features/SidebarSessionRow.vue",
  "features/WorkspacePane.vue",
  "features/backend-capabilities.ts",
  "features/session-connection.ts",
  "features/session-view.ts",
  "features/toasts.ts",
  "i18n/index.ts",
];
const outputName = entry => entry.replace(/\.\w+$/, "").replaceAll("/", "-");

/** Compiles the app into a new directory and returns it; the caller removes it. */
export async function compileApp() {
  // Beside the app's own packages, so that both find the same Vue.
  const out = await mkdtemp(join(root, "node_modules/.test-app-"));
  try {
    // In a process of its own: Vite sets NODE_ENV, which the tests would inherit.
    await promisify(execFile)(process.execPath, [fileURLToPath(import.meta.url), out], {
      cwd: root,
      env: { ...process.env, NODE_ENV: "development" },
    });
  } catch (cause) {
    await removeApp(out);
    throw cause;
  }
  return out;
}
export const removeApp = out => rm(out, { recursive: true, force: true });

/** `load` imports one of the entries; `close` removes the copy if it was compiled for this file alone. */
export async function openApp() {
  const shared = process.env[SHARED];
  const out = shared ?? (await compileApp());
  return {
    load(entry) {
      if (!ENTRIES.includes(entry)) throw Error(`${entry} is not compiled for tests: add it to ENTRIES`);
      return import(pathToFileURL(join(out, `${outputName(entry)}.mjs`)).href);
    },
    close: async () => {
      if (!shared) await removeApp(out);
    },
  };
}

async function build(out) {
  const [vite, { default: vue }] = await Promise.all([import("vite"), import("@vitejs/plugin-vue")]);
  await vite.build({
    configFile: false,
    root,
    mode: "development",
    logLevel: "error",
    plugins: [vue()],
    publicDir: false,
    build: {
      ssr: true,
      outDir: out,
      emptyOutDir: false,
      minify: false,
      sourcemap: true,
      rolldownOptions: {
        input: Object.fromEntries(ENTRIES.map(entry => [outputName(entry), join(root, "src", entry)])),
        output: { entryFileNames: "[name].mjs", chunkFileNames: "chunks/[name]-[hash].mjs" },
      },
    },
  });
}
if (process.argv[1] === fileURLToPath(import.meta.url)) await build(process.argv[2]);
