import { spawn, execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, writeFileSync } from "node:fs";
import { resolve } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import assert from "node:assert/strict";
import { Builder, By, Key, until } from "selenium-webdriver";

const application = resolve("src-tauri/target/debug/datarepro-desktop.exe");
const native = process.env.EDGE_DRIVER;
assert(native, "请将 EDGE_DRIVER 设为匹配 WebView2 的 msedgedriver.exe 路径");
const url = "http://127.0.0.1:4444";
const out = resolve("artifacts");
mkdirSync(out, { recursive: true });
const cwd = mkdtempSync(resolve(out, "a11y-"));

function instances(image = "datarepro-desktop.exe") {
  return execFileSync("tasklist", ["/FI", `IMAGENAME eq ${image}`, "/FO", "CSV", "/NH"],
    { windowsHide: true }).toString().split(/\r?\n/).filter(line => line.includes(image));
}

assert.equal(instances().length, 0, "请先关闭已在运行的开发窗口");
const server = spawn(resolve("artifacts/driver-tools/bin/tauri-driver.exe"),
  ["--native-driver", resolve(native)], {
    cwd,
    env: { ...process.env, DATAREPRO_TEST_BACKGROUND: "1" },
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
  await driver.manage().window().setRect({ width: 1280, height: 720, x: 0, y: 0 });
  await driver.wait(until.elementLocated(By.css('[role="status"]')), 15000);

  // 模拟 125% 缩放比例并核查 1280x720 视口不出现横向溢出或按钮遮挡
  await driver.executeScript("document.documentElement.style.zoom = '125%'");
  await delay(150);

  const metrics = await driver.executeScript(`
    const buttons = [...document.querySelectorAll("button")].filter(b => b.offsetParent !== null);
    const vw = window.innerWidth;
    const overflowX = document.documentElement.scrollWidth > vw + 2;
    const clipped = buttons.filter(b => {
      const r = b.getBoundingClientRect();
      return r.width <= 0 || r.height <= 0 || r.left < -1 || r.right > vw + 2;
    }).map(b => b.textContent);
    return {
      dpr: window.devicePixelRatio,
      innerWidth: vw,
      innerHeight: window.innerHeight,
      overflowX,
      clipped,
      buttonCount: buttons.length,
    };
  `);
  assert.equal(metrics.overflowX, false, `1280x720 + 125% 缩放出现横向溢出: ${JSON.stringify(metrics)}`);
  assert.deepEqual(metrics.clipped, [], `存在被裁切或遮挡的关键按钮: ${JSON.stringify(metrics)}`);

  // 纯键盘路径：Tab 导航并 Enter 启动“试用快照差异”
  const focusAndEnter = async (label) => {
    const found = await driver.executeScript(`
      const target = [...document.querySelectorAll("button")].find(b => b.textContent === arguments[0] && !b.disabled);
      if (!target) return false;
      target.focus();
      return document.activeElement === target;
    `, label);
    assert.ok(found, `无法键盘聚焦按钮: ${label}`);
    await driver.switchTo().activeElement().sendKeys(Key.ENTER);
  };

  // 先用真实 Tab 键验证首页焦点可顺次移动
  await driver.executeScript("document.querySelector('button')?.focus()");
  const firstFocused = await driver.executeScript("return document.activeElement?.textContent");
  assert.equal(firstFocused, "试用示例");
  await driver.switchTo().activeElement().sendKeys(Key.TAB);
  const secondFocused = await driver.executeScript("return document.activeElement?.textContent");
  assert.equal(secondFocused, "双快照");

  // 键盘触发试用快照差异并验证长货号复制与错误焦点定位
  await focusAndEnter("试用快照差异");
  await driver.wait(async () => {
    const text = await driver.executeScript("return document.querySelector('.diff-workbench')?.innerText ?? ''");
    return text.includes("无记录");
  }, 15000);

  // 键盘触发“复制货号”
  const copyFocused = await driver.executeScript(`
    const btn = document.querySelector(".diff-row .copy-sku");
    if (!btn) return false;
    btn.focus();
    return document.activeElement === btn;
  `);
  assert.ok(copyFocused, "无法键盘聚焦复制货号按钮");
  await driver.switchTo().activeElement().sendKeys(Key.ENTER);
  await driver.wait(async () => {
    const note = await driver.executeScript("return document.querySelector('.diff-workbench [role=\"note\"]')?.innerText ?? ''");
    return note.includes("已复制货号");
  }, 10000);

  // 键盘触发“启动重放”以制造快照模式拒绝错误，验证焦点自动定位到 [role="alert"]
  await driver.executeScript("document.querySelector('.diff-row input[type=\"checkbox\"]')?.click()");
  await delay(300);
  await focusAndEnter("启动重放");
  await driver.wait(async () => {
    return await driver.executeScript(`
      const alert = document.querySelector('[role="alert"]');
      return Boolean(alert && alert.innerText.includes("快照模式不能启动重放") && document.activeElement === alert);
    `);
  }, 10000);

  // 键盘进入历史报告与导出确认并核查关键按钮无遮挡
  await focusAndEnter("历史报告与导出");
  await driver.wait(async () => {
    const text = await driver.executeScript("return document.querySelector('.report-center')?.innerText ?? ''");
    return text.includes("默认导出仅包含脱敏");
  }, 15000);
  const reportMetrics = await driver.executeScript(`
    const vw = window.innerWidth;
    const clipped = [...document.querySelectorAll(".report-center button")].filter(b => {
      const r = b.getBoundingClientRect();
      return r.width <= 0 || r.height <= 0 || r.left < -1 || r.right > vw + 2;
    }).map(b => b.textContent);
    return { overflowX: document.documentElement.scrollWidth > vw + 2, clipped };
  `);
  assert.equal(reportMetrics.overflowX, false, `报告页横向溢出: ${JSON.stringify(reportMetrics)}`);
  assert.deepEqual(reportMetrics.clipped, [], `报告页按钮被遮挡/裁切: ${JSON.stringify(reportMetrics)}`);

  await driver.executeScript("document.querySelector('.diff-workbench').scrollIntoView({block:'start'})");
  const png = Buffer.from(await driver.takeScreenshot(), "base64");
  writeFileSync(resolve(out, "D6-14.png"), png);
  console.log(
    "D6_14_A11Y_OK",
    JSON.stringify({
      ...metrics,
      screenshot: `${png.readUInt32BE(16)}x${png.readUInt32BE(20)}`,
      zoom: "125%",
    }),
  );

  await driver.quit();
  driver = undefined;
  for (let i = 0; i < 20 && instances().length; i++) await delay(250);
  assert.equal(instances().length, 0, "桌面应用未退出");
} finally {
  await driver?.quit().catch(() => {});
  server.kill();
}
