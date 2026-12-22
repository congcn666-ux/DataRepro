import { spawn, execFileSync } from "node:child_process";
import { mkdirSync, existsSync, readFileSync, readdirSync, writeFileSync, mkdtempSync } from "node:fs";
import { resolve } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import assert from "node:assert/strict";
import { Builder, By, until } from "selenium-webdriver";

const application = resolve("src-tauri/target/debug/datarepro-desktop.exe");
const native = process.env.EDGE_DRIVER;
assert(native, "请将 EDGE_DRIVER 设为匹配 WebView2 的 msedgedriver.exe 路径");
const url = "http://127.0.0.1:4444";
const out = resolve("artifacts");
mkdirSync(out, { recursive: true });
const cwd = mkdtempSync(resolve(out, "smoke-"));
function instances() {
  return execFileSync("tasklist", ["/FI", "IMAGENAME eq datarepro-desktop.exe", "/FO", "CSV", "/NH"],
    { windowsHide: true }).toString().split(/\r?\n/).filter(line => line.includes("datarepro-desktop.exe"));
}
const before = instances();
assert.equal(before.length, 0, "请先关闭已在运行的开发窗口");
const server = spawn(resolve("artifacts/driver-tools/bin/tauri-driver.exe"),
  ["--native-driver", resolve(native)], { cwd, windowsHide: true, stdio: "inherit" });
let driver;
let app;
try {
  let ready = false;
  for (let i = 0; i < 80; i++) {
    assert.equal(server.exitCode, null, "驱动已退出");
    const response = await fetch(url + "/status").catch(() => null);
    if (response?.ok && (await response.json()).value.ready) {
      ready = true;
      break;
    }
    await delay(125);
  }
  assert(ready, "驱动未就绪");
  let capabilities = { browserName: "wry", "tauri:options": { application } };
  if (process.env.GITHUB_ACTIONS === "true") {
    const profile = mkdtempSync(resolve(out, "webview-"));
    app = spawn(application, [], {
      cwd, windowsHide: true, stdio: "inherit",
      env: {
        ...process.env,
        WEBVIEW2_USER_DATA_FOLDER: profile,
        WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: "--remote-debugging-port=0 --disable-gpu",
      },
    });
    const address = resolve(profile, "EBWebView/DevToolsActivePort");
    for (let i = 0; i < 300 && !existsSync(address); i++) {
      assert.equal(app.exitCode, null, "原生窗口提前退出");
      await delay(100);
    }
    assert(existsSync(address), "独立 WebView2 配置目录没有生成调试端口");
    const port = Number.parseInt(readFileSync(address, "utf8"), 10);
    assert(port > 0 && port < 65536);
    capabilities = {
      browserName: "webview2",
      "ms:edgeOptions": { debuggerAddress: "127.0.0.1:" + port },
    };
  }
  driver = await new Builder().usingServer(url).withCapabilities(capabilities).build();
  await driver.wait(until.elementLocated(By.css('[role="status"]')), 15000);
  assert.equal(await driver.findElement(By.css("h1")).getText(), "DataRepro");
  assert.equal(await driver.findElement(By.css('[role="status"]')).getText(), "尚未打开项目");
  assert.equal(instances().length, 1);
  const png = Buffer.from(await driver.takeScreenshot(), "base64");
  writeFileSync(resolve(out, "window.png"), png);
  console.log("WebView2", png.readUInt32BE(16), png.readUInt32BE(20));
  await driver.quit();
  driver = undefined;
  if (app && app.exitCode === null) {
    execFileSync("powershell.exe", ["-NoProfile", "-Command",
      "if (!(Get-Process -Id " + app.pid + ").CloseMainWindow()) { exit 1 }"],
      { windowsHide: true });
  }
  for (let i = 0; i < 20 && instances().length; i++) await delay(250);
  assert.equal(instances().length, 0, "桌面应用未退出");
  assert.deepEqual(readdirSync(cwd), []);
} finally {
  await driver?.quit().catch(() => {});
  if (app && app.exitCode === null) app.kill();
  server.kill();
}
