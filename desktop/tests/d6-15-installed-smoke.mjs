import { spawn, execFileSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, writeFileSync } from "node:fs";
import { resolve } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import assert from "node:assert/strict";
import { Builder, By, until } from "selenium-webdriver";

const application = process.env.DATAREPRO_INSTALLED_APP;
assert(application && existsSync(application), `找不到已安装的桌面程序: ${application}`);
const native = process.env.EDGE_DRIVER;
assert(native && existsSync(native), "请将 EDGE_DRIVER 设为匹配 WebView2 的 msedgedriver.exe 路径");
const isolatedLocalAppData = process.env.DATAREPRO_ISOLATED_LOCALAPPDATA;
assert(isolatedLocalAppData, "请设置 DATAREPRO_ISOLATED_LOCALAPPDATA");

const url = "http://127.0.0.1:4444";
const out = resolve("artifacts/release");
mkdirSync(out, { recursive: true });
const cwd = mkdtempSync(resolve(out, "installed-smoke-"));

function instances(image = "datarepro-desktop.exe") {
  return execFileSync("tasklist", ["/FI", `IMAGENAME eq ${image}`, "/FO", "CSV", "/NH"],
    { windowsHide: true }).toString().split(/\r?\n/).filter(line => line.includes(image));
}

assert.equal(instances().length, 0, "请先关闭已在运行的桌面程序");

// 构造不含任何开发工具（Rust/Cargo/Node/Python/Java）的纯净 Windows 系统 PATH
const cleanSystemPath = [
  process.env.SystemRoot ? `${process.env.SystemRoot}\\System32` : "C:\\Windows\\System32",
  process.env.SystemRoot ? `${process.env.SystemRoot}\\System32\\Wbem` : "C:\\Windows\\System32\\Wbem",
  process.env.SystemRoot ? `${process.env.SystemRoot}\\System32\\WindowsPowerShell\\v1.0` : "C:\\Windows\\System32\\WindowsPowerShell\\v1.0",
].join(";");

const server = spawn(resolve("artifacts/driver-tools/bin/tauri-driver.exe"),
  ["--native-driver", resolve(native)], {
    cwd,
    env: {
      ...process.env,
      PATH: cleanSystemPath,
      LOCALAPPDATA: isolatedLocalAppData,
      DATAREPRO_TEST_BACKGROUND: "1",
    },
    windowsHide: true,
    stdio: "inherit",
  });

let driver;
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
  driver = await new Builder().usingServer(url)
    .withCapabilities({ browserName: "wry", "tauri:options": { application } }).build();
  await driver.wait(until.elementLocated(By.css('[role="status"]')), 15000);
  assert.equal(await driver.findElement(By.css("h1")).getText(), "DataRepro");

  const textOf = async (selector) => driver.executeScript(
    "return document.querySelector(arguments[0])?.innerText ?? ''", selector);
  const clickText = async (label) => driver.executeScript(`
    const button = [...document.querySelectorAll("button")].find(item => item.textContent === arguments[0]);
    if (!button) throw new Error("missing button " + arguments[0]);
    button.click();
  `, label);
  const buttonEnabled = async (label) => driver.executeScript(`
    const button = [...document.querySelectorAll("button")].find(item => item.textContent === arguments[0]);
    return Boolean(button && !button.disabled);
  `, label);

  // 1. 离线 S1 比对与约简
  try {
  await clickText("试用差异");
  await driver.wait(async () => {
    const alert = await textOf('[role="alert"]');
    if (alert) throw new Error(`试用差异失败: ${alert}`);
    return (await textOf(".run-center")).includes("指纹 sha256:");
  }, 15000);
  await driver.wait(async () => await buttonEnabled("核对指纹"), 10000);
  await clickText("核对指纹");
  await driver.wait(async () => (await textOf(".run-center")).includes("两侧指纹可复用") && await buttonEnabled("开始运行"), 10000);
  await clickText("开始运行");
  await driver.wait(async () => {
    const alert = await textOf('[role="alert"]');
    if (alert) throw new Error(alert);
    return (await textOf(".run-center")).includes("运行结束");
  }, 60000);
  await clickText("打开差异工作台");
  await driver.wait(async () => (await textOf(".diff-workbench")).includes("匹配 5"), 15000);
  const selectedCount = async () => Number((await textOf(".diff-workbench")).match(/已选 (\d+)/)?.[1] ?? 0);
  const pick = async (label) => {
    const before = await selectedCount();
    const clicked = await driver.executeScript(`
      const row = [...document.querySelectorAll(".diff-row")].find(item => item.textContent.includes(arguments[0]));
      if (!row) return "missing";
      const box = row.querySelector("input[type='checkbox']");
      if (!box) return "missing";
      if (box.checked) return "checked";
      box.click();
      return "clicked";
    `, label);
    if (clicked === "clicked") {
      await driver.wait(async () => (await selectedCount()) > before && await buttonEnabled("启动重放"), 10000);
    }
    return clicked !== "missing";
  };
  let foundMissing = await pick("00123");
  let foundAmount = await pick("amount");
  for (let i = 0; i < 4 && !(foundMissing && foundAmount); i++) {
    if (!(await buttonEnabled("下一页"))) break;
    await clickText("下一页");
    await delay(250);
    foundMissing = foundMissing || await pick("00123");
    foundAmount = foundAmount || await pick("amount");
  }
  assert.ok(foundMissing && foundAmount, "未选中 S1 双条件");
  await driver.wait(async () => await buttonEnabled("启动重放"), 10000);
  await clickText("启动重放");
  await driver.wait(async () => (await textOf(".diff-workbench [role='note']")).includes("目标已冻结"), 10000);
  await driver.executeScript(`
    const setBudget = (label, value) => {
      const el = [...document.querySelectorAll(".reduce-budget-bar label")].find(item => item.textContent.includes(label));
      const input = el?.querySelector("input");
      const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set;
      setter.call(input, value);
      input.dispatchEvent(new Event("input", { bubbles: true }));
    };
    setBudget("候选预算", "2");
    setBudget("时间预算", "60000");
  `);
  await clickText("开始约简");
  await driver.wait(async () => {
    const alert = await textOf('[role="alert"]');
    if (alert) throw new Error(alert);
    return (await textOf(".reduce-progress")).includes("部分完成");
  }, 60000);

  // 2. 离线 S1 案例保存与修复对照（B / 局部修复 C / 全修复 C）
  await clickText("试用案例与修复");
  await driver.wait(async () => (await textOf(".case-library")).includes("保存已复验案例"), 20000);
  await clickText("保存已复验案例");
  await driver.wait(async () => {
    const alert = await textOf('[role="alert"]');
    if (alert) throw new Error(alert);
    return (await textOf(".case-library")).includes("已保存已复验案例 s1_case");
  }, 30000);
  const pickCandidate = async (value) => {
    await driver.executeScript(`
      const select = document.querySelectorAll(".case-verify-bar select")[1];
      select.value = arguments[0];
      select.dispatchEvent(new Event("change", { bubbles: true }));
    `, value);
  };
  await pickCandidate("defect_b");
  await clickText("完整修复验证");
  await driver.wait(async () => (await textOf(".verify-combined")).includes("原问题仍在"), 30000);
  await pickCandidate("fixed_c");
  await clickText("完整修复验证");
  await driver.wait(async () => (await textOf(".verify-combined")).includes("完整回归通过"), 30000);

  const png = Buffer.from(await driver.takeScreenshot(), "base64");
  writeFileSync(resolve(out, "D6-15-installed.png"), png);
  console.log("D6_15_INSTALLED_DESKTOP_OK", `${png.readUInt32BE(16)}x${png.readUInt32BE(20)}`);
  } catch (err) {
    const body = await driver.findElement(By.css("main")).getText().catch(() => "");
    throw new Error(`${err instanceof Error ? err.message : err}\n${body}`);
  }

  await driver.quit();
  driver = undefined;
  for (let i = 0; i < 20 && instances().length; i++) await delay(250);
  assert.equal(instances().length, 0, "安装版桌面应用退出后存在残留进程");
  for (const bin of [
    "datarepro-sample-adapter-a.exe",
    "datarepro-sample-adapter-b.exe",
    "datarepro-sample-adapter-c.exe",
    "datarepro-sample-adapter-new-error.exe",
  ]) {
    assert.equal(instances(bin).length, 0, `安装版内置适配器存在残留进程: ${bin}`);
  }
} finally {
  await driver?.quit().catch(() => {});
  server.kill();
}
