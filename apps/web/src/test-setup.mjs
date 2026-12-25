import { compileApp, removeApp, SHARED } from "./compiled-app.mjs";

/** Run once by `node --test --test-global-setup`, before and after all test files, which inherit its environment. */
let out;
export async function globalSetup() {
  try {
    out = await compileApp();
    process.env[SHARED] = out;
  } catch (cause) {
    // Source that does not compile fails the tests that load it, not every test there is.
    console.error("The app did not compile for the tests:", cause);
  }
}
export async function globalTeardown() {
  if (out) await removeApp(out);
}
