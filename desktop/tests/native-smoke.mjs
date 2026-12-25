import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readdirSync } from "node:fs";
import { resolve } from "node:path";

const out = resolve("artifacts");
mkdirSync(out, { recursive: true });
const cwd = mkdtempSync(resolve(out, "native-"));
const result = spawnSync(resolve("src-tauri/target/debug/datarepro-desktop.exe"), [], {
  cwd,
  env: {
    ...process.env,
    DATAREPRO_TEST_BACKGROUND: "1",
    WEBVIEW2_USER_DATA_FOLDER: mkdtempSync(resolve(out, "profile-")),
  },
  windowsHide: true,
  timeout: 45000,
  encoding: "utf8",
});
console.log(result.stdout, result.stderr);
if (result.error) throw result.error;
assert.equal(result.status, 0);
assert.match(result.stdout, /DATAREPRO_SMOKE_OK \d+x\d+/);
assert.deepEqual(readdirSync(cwd), []);
