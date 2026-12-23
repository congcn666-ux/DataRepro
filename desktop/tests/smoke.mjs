import { spawn, execFileSync } from "node:child_process";
import { mkdirSync, readdirSync, writeFileSync, mkdtempSync } from "node:fs";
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
  assert.equal(await driver.findElement(By.css('[role="status"]')).getText(), "尚未打开项目");
  await driver.findElement(By.xpath("//button[text()='试用示例']")).click();
  await driver.wait(async () => {
    const text = await driver.findElement(By.css('[role="status"]')).getText();
    return text.includes("试用示例") && text.includes("试用");
  }, 10000);
  await driver.wait(until.elementLocated(By.css(".history")), 10000);
  assert.match(await driver.findElement(By.css(".history")).getText(), /左 \/ 右/);
  const version = await driver.findElement(By.css(".filters input"));
  await version.clear();
  await version.sendKeys("不存在");
  await driver.findElement(By.xpath("//button[text()='筛选历史']")).click();
  await driver.wait(async () => (await driver.findElement(By.css(".history")).getText()).includes("没有匹配的运行"), 10000);
  await version.clear();
  await version.sendKeys("左");
  await driver.findElement(By.xpath("//button[text()='筛选历史']")).click();
  await driver.wait(async () => (await driver.findElement(By.css(".history")).getText()).includes("左 / 右"), 10000);
  await driver.findElement(By.xpath("//button[text()='复制运行']")).click();
  await driver.wait(until.elementLocated(By.css('[role="note"], [role="alert"]')), 10000);
  const cloneAlert = await driver.findElements(By.css('[role="alert"]'));
  assert.equal(cloneAlert.length, 0, cloneAlert.length ? await cloneAlert[0].getText() : "");
  await driver.wait(async () => (await driver.findElement(By.css('[role="note"]')).getText()).includes("历史未改"), 10000);
  await driver.findElement(By.xpath("//button[text()='预览清理']")).click();
  await driver.wait(async () => (await driver.findElement(By.css('[role="note"]')).getText()) === "归档预览不删除文件", 10000);
  await driver.findElement(By.xpath("//button[text()='检查左侧样本']")).click();
  await driver.wait(async () => (await driver.findElement(By.css(".inspect")).getText()).includes("s0_left.csv"), 10000);
  await driver.findElement(By.xpath("//button[text()='采样预览']")).click();
  await driver.wait(async () => {
    const alerts = await driver.findElements(By.css('[role="alert"]'));
    if (alerts.length) throw new Error(await alerts[0].getText());
    const results = await driver.findElements(By.css(".inspect-result"));
    return results.length > 0 && (await results[0].getText()).includes("采样预览");
  }, 15000);
  assert.match(await driver.findElement(By.css(".inspect-result")).getText(), /10 行/);
  assert.equal(instances().length, 1);
  await driver.executeScript("document.querySelector('.inspect-result').scrollIntoView({block:'center'})");
  const png = Buffer.from(await driver.takeScreenshot(), "base64");
  writeFileSync(resolve(out, "window.png"), png);
  console.log("WebView2", png.readUInt32BE(16), png.readUInt32BE(20));
  await driver.findElement(By.xpath("//button[text()='检查右侧样本']")).click();
  await driver.wait(async () => (await driver.findElement(By.css(".inspect")).getText()).includes("s0_right_reordered.csv"), 10000);
  assert.equal((await driver.findElements(By.css(".inspect-result"))).length, 0);
  await driver.wait(until.elementLocated(By.css(".rules")), 10000);
  const setRuleInput = async (label, value) => {
    await driver.executeScript(`
      const field = [...document.querySelectorAll(".rules label")].find(item => item.textContent.includes(arguments[0]));
      const input = field.querySelector("input");
      const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set;
      setter.call(input, arguments[1]);
      input.dispatchEvent(new Event("input", { bubbles: true }));
    `, label, value);
  };
  await setRuleInput("忽略字段", "sku");
  await driver.findElement(By.xpath("//button[text()='检查冲突']")).click();
  await driver.wait(async () => {
    const notes = await driver.findElements(By.css(".rules [role='note']"));
    return notes.length > 0 && (await notes[0].getText()).includes("冲突规则不能运行");
  }, 10000);
  await setRuleInput("忽略字段", "");
  await driver.findElement(By.xpath("//button[text()='预演影响']")).click();
  await driver.wait(async () => {
    const alerts = await driver.findElements(By.css('[role="alert"]'));
    if (alerts.length) throw new Error(await alerts[0].getText());
    const impact = await driver.findElements(By.css(".rule-impact"));
    return impact.length > 0 && (await impact[0].getText()).includes("键合并");
  }, 15000);
  await driver.findElement(By.xpath("//button[text()='保存新修订']")).click();
  await driver.wait(async () => {
    const notes = await driver.findElements(By.css(".rules [role='note']"));
    return notes.length > 0 && (await notes[0].getText()).includes("已保存修订 2");
  }, 10000);
  await driver.findElement(By.xpath("//button[normalize-space()='回看修订 1']")).click();
  await driver.wait(async () => (await driver.findElement(By.css(".rules")).getText()).includes("正在回看修订 1"), 10000);
  await driver.executeScript("document.querySelector('.rules').scrollIntoView({block:'center'})");
  const rulePng = Buffer.from(await driver.takeScreenshot(), "base64");
  writeFileSync(resolve(out, "window.png"), rulePng);
  console.log("WebView2", rulePng.readUInt32BE(16), rulePng.readUInt32BE(20));
  await driver.findElement(By.xpath("//button[text()='试用运行']")).click();
  await driver.wait(until.elementLocated(By.css(".run-center")), 15000);
  await driver.wait(async () => (await driver.findElement(By.css(".run-center")).getText()).includes("指纹 sha256:"), 15000);
  const runText = await driver.findElement(By.css(".run-center")).getText();
  assert.match(runText, /可重置/);
  assert.match(runText, /种子 sha256:/);
  await driver.findElement(By.xpath("//button[text()='核对指纹']")).click();
  await driver.wait(async () => {
    const alerts = await driver.findElements(By.css('[role="alert"]'));
    if (alerts.length) throw new Error(await alerts[0].getText());
    const notes = await driver.findElements(By.css(".run-center [role='note']"));
    const start = await driver.findElement(By.xpath("//button[text()='开始运行']"));
    return notes.length > 0 && (await notes[0].getText()).includes("两侧指纹可复用") && await start.isEnabled();
  }, 10000);
  await driver.findElement(By.xpath("//button[text()='开始运行']")).click();
  try {
    await driver.wait(async () => {
      const alerts = await driver.findElements(By.css('[role="alert"]'));
      if (alerts.length) throw new Error(await alerts[0].getText());
      const notes = await driver.findElements(By.css(".run-center [role='note']"));
      return notes.length > 0 && (await notes[0].getText()).includes("运行结束");
    }, 30000);
  } catch (err) {
    const body = await driver.findElement(By.css("main")).getText();
    throw new Error(`${err instanceof Error ? err.message : err}\n${body}`);
  }
  const doneText = await driver.findElement(By.css(".run-center")).getText();
  assert.match(doneText, /子进程已回收/);
  assert.match(doneText, /差异 /);
  await driver.executeScript("document.querySelector('.run-center').scrollIntoView({block:'center'})");
  const runPng = Buffer.from(await driver.takeScreenshot(), "base64");
  writeFileSync(resolve(out, "window.png"), runPng);
  console.log("WebView2", runPng.readUInt32BE(16), runPng.readUInt32BE(20));
  await driver.quit();
  driver = undefined;
  for (let i = 0; i < 20 && instances().length; i++) await delay(250);
  assert.equal(instances().length, 0, "桌面应用未退出");
  assert.deepEqual(readdirSync(cwd), []);
} finally {
  await driver?.quit().catch(() => {});
  server.kill();
}
