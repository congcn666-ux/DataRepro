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
function instances(image = "datarepro-desktop.exe") {
  return execFileSync("tasklist", ["/FI", `IMAGENAME eq ${image}`, "/FO", "CSV", "/NH"],
    { windowsHide: true }).toString().split(/\r?\n/).filter(line => line.includes(image));
}
const before = instances();
assert.equal(before.length, 0, "请先关闭已在运行的开发窗口");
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
  try {
  await clickText("试用差异");
  await driver.wait(async () => (await driver.findElement(By.css('[role="status"]')).getText()).includes("差异试用"), 15000);
  await driver.wait(async () => (await textOf(".run-center")).includes("指纹 sha256:"), 15000);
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
  await driver.wait(async () => (await textOf(".diff-workbench")).includes("已选"), 15000);
  const selectedCount = async () => Number((await textOf(".diff-workbench")).match(/已选 (\d+)/)?.[1] ?? 0);
  const selectVisible = async () => {
    const before = await selectedCount();
    const selected = await driver.executeScript(`
      const box = document.querySelector(".diff-row input[type='checkbox']");
      if (!box) return false;
      if (!box.checked) box.click();
      return true;
    `);
    assert.ok(selected, "当前页没有可见差异行");
    await driver.wait(async () => (await selectedCount()) > before, 10000);
  };
  await selectVisible();
  const pageMark = async () => textOf(".diff-row");
  const goNext = async () => {
    await driver.wait(async () => await buttonEnabled("下一页"), 10000);
    const mark = await pageMark();
    await clickText("下一页");
    await driver.wait(async () => (await pageMark()) !== mark, 10000);
  };
  await goNext();
  await selectVisible();
  await goNext();
  await selectVisible();
  try {
    assert.match(await textOf(".diff-workbench"), /已选 3 项/);
  } catch (err) {
    throw new Error(`${err instanceof Error ? err.message : err}\n${await textOf(".diff-workbench")}\n${await textOf("main")}`);
  }
  await driver.executeScript(`
    const input = [...document.querySelectorAll(".diff-workbench label")].find(item => item.textContent.includes("键")).querySelector("input");
    const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set;
    setter.call(input, "00123");
    input.dispatchEvent(new Event("input", { bubbles: true }));
  `);
  await clickText("筛选差异");
  await driver.wait(async () => /隐藏 [1-9]/.test(await textOf(".diff-workbench")), 10000);
  await driver.executeScript(`
    const input = [...document.querySelectorAll(".diff-workbench label")].find(item => item.textContent.includes("键")).querySelector("input");
    const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set;
    setter.call(input, "");
    input.dispatchEvent(new Event("input", { bubbles: true }));
  `);
  await clickText("筛选差异");
  await driver.wait(async () => (await textOf(".diff-workbench")).includes("匹配 5"), 10000);
  const pick = async (label) => driver.executeScript(`
    const row = [...document.querySelectorAll(".diff-row")].find(item => item.textContent.includes(arguments[0]));
    if (!row) return false;
    const box = row.querySelector("input[type='checkbox']");
    if (box && !box.checked) box.click();
    return true;
  `, label);
  for (let i = 0; i < 4 && await buttonEnabled("上一页"); i++) await clickText("上一页");
  let foundMissing = await pick("00123");
  let foundAmount = await pick("amount");
  for (let i = 0; i < 3 && !(foundMissing && foundAmount); i++) {
    if (!(await buttonEnabled("下一页"))) break;
    await clickText("下一页");
    await delay(200);
    foundMissing = foundMissing || await pick("00123");
    foundAmount = foundAmount || await pick("amount");
  }
  assert.ok(foundMissing && foundAmount, "未选中 S1 双条件");
  await driver.wait(async () => await buttonEnabled("预览目标"), 10000);
  await clickText("预览目标");
  await driver.wait(async () => (await textOf(".diff-preview")).includes("00123 缺失") || (await textOf('[role="alert"]')).length > 0, 10000);
  if (await textOf('[role="alert"]')) throw new Error(await textOf('[role="alert"]'));
  const preview = await textOf(".diff-preview");
  assert.match(preview, /00123 缺失/);
  assert.match(preview, /123 的 amount/);
  await clickText("查看证据");
  await driver.wait(async () => (await textOf(".diff-evidence")).length > 0, 10000);
  await driver.executeScript("document.querySelector('.diff-workbench').scrollIntoView({block:'center'})");
  const diffPng = Buffer.from(await driver.takeScreenshot(), "base64");
  writeFileSync(resolve(out, "window.png"), diffPng);
  writeFileSync(resolve(out, "D6-08.png"), diffPng);
  console.log("WebView2", diffPng.readUInt32BE(16), diffPng.readUInt32BE(20));
  await clickText("启动重放");
  await driver.wait(async () => (await textOf(".diff-workbench [role='note']")).includes("目标已冻结"), 10000);
  await driver.executeScript(`
    const setBudget = (label, value) => {
      const el = [...document.querySelectorAll(".reduce-budget-bar label")].find(item => item.textContent.includes(label));
      const input = el?.querySelector("input");
      if (!input) throw new Error("missing budget input " + label);
      const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set;
      setter.call(input, value);
      input.dispatchEvent(new Event("input", { bubbles: true }));
    };
    setBudget("候选预算", "3");
    setBudget("时间预算", "60000");
  `);
  await clickText("开始约简");
  await driver.wait(async () => {
    const alert = await textOf('[role="alert"]');
    if (alert) throw new Error(alert);
    const panel = await textOf(".reduce-progress");
    return panel.includes("部分完成") && panel.includes("未独立复验");
  }, 60000);
  const reduceText = await textOf(".reduce-progress");
  assert.match(reduceText, /原始 1000 行/);
  assert.match(reduceText, /耗时来源/);
  assert.match(reduceText, /试验 \d+ ms/);
  assert.match(reduceText, /缓存 \d+ ms/);
  assert.match(reduceText, /复验 \d+ ms/);
  assert.match(reduceText, /清理 \d+ ms/);
  assert.ok(!reduceText.includes("%"), "约简进度不应虚构完成百分比");
  const bestSeries = await driver.executeScript(
    "return [...document.querySelectorAll('.reduce-curve circle')].map(el => Number(el.getAttribute('data-best')))",
  );
  assert.ok(bestSeries.length >= 1, "缺少最佳行数曲线点");
  for (let i = 1; i < bestSeries.length; i++) {
    assert.ok(bestSeries[i] <= bestSeries[i - 1], `最佳行数反弹: ${bestSeries}`);
  }
  await driver.executeScript("document.querySelector('.reduce-candidates button')?.click()");
  await driver.wait(async () => (await textOf(".candidate-detail")).includes("删去区间："), 10000);
  await clickText("查看已登记样本");
  await driver.wait(async () => (await textOf(".reduce-sample")).includes("checkpoint_best.csv"), 10000);
  await driver.executeScript("document.querySelector('.reduce-progress').scrollIntoView({block:'start'})");
  const reducePng = Buffer.from(await driver.takeScreenshot(), "base64");
  writeFileSync(resolve(out, "window.png"), reducePng);
  writeFileSync(resolve(out, "D6-09.png"), reducePng);
  console.log("WebView2", reducePng.readUInt32BE(16), reducePng.readUInt32BE(20));

  // D6-10: 中途离开、回到任务、取消并重开回看历史与检查点恢复子任务
  await driver.executeScript(`
    const setBudget = (label, value) => {
      const el = [...document.querySelectorAll(".reduce-budget-bar label")].find(item => item.textContent.includes(label));
      const input = el?.querySelector("input");
      const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set;
      setter.call(input, value);
      input.dispatchEvent(new Event("input", { bubbles: true }));
    };
    setBudget("候选预算", "20");
    setBudget("时间预算", "60000");
  `);
  await clickText("开始约简");
  await driver.wait(async () => (await textOf(".reduce-progress")).includes("约简运行中"), 15000);
  await clickText("离开约简视图");
  await driver.wait(async () => (await textOf(".reduce-progress")) === "", 10000);
  await clickText("回到约简任务");
  await driver.wait(async () => (await textOf(".reduce-progress")).includes("父运行只读保护"), 10000);
  if (await buttonEnabled("取消约简")) {
    await clickText("取消约简");
  }
  await driver.wait(async () => {
    const alert = await textOf('[role="alert"]');
    if (alert) throw new Error(alert);
    const panel = await textOf(".reduce-progress");
    return panel.includes("已取消") || panel.includes("部分完成");
  }, 60000);
  assert.equal(await buttonEnabled("取消约简"), false, "取消后应禁用重复提交");
  await clickText("约简历史与恢复");
  await driver.wait(async () => (await textOf(".reduce-history")).includes("run_reduce_"), 10000);
  await driver.executeScript("document.querySelector('.reduce-history button')?.click()");
  await driver.wait(async () => (await textOf(".reduce-progress")).includes("已从持久记录恢复"), 10000);
  assert.match(await textOf(".reduce-unverified"), /未确认项/);
  await clickText("从检查点恢复子任务");
  await driver.wait(async () => {
    const alert = await textOf('[role="alert"]');
    if (alert) throw new Error(alert);
    return (await textOf(".reduce-progress [role='note']")).includes("父运行未改");
  }, 30000);
  await driver.executeScript("document.querySelector('.reduce-progress').scrollIntoView({block:'start'})");
  const recoveryPng = Buffer.from(await driver.takeScreenshot(), "base64");
  writeFileSync(resolve(out, "window.png"), recoveryPng);
  writeFileSync(resolve(out, "D6-10.png"), recoveryPng);
  console.log("WebView2", recoveryPng.readUInt32BE(16), recoveryPng.readUInt32BE(20));
  assert.equal(instances("datarepro-sample-adapter-a.exe").length, 0, "左侧样例适配器子进程未退出");
  assert.equal(instances("datarepro-sample-adapter-b.exe").length, 0, "右侧样例适配器子进程未退出");
  await clickText("试用快照差异");
  await driver.wait(async () => (await driver.findElement(By.css('[role="status"]')).getText()).includes("快照差异试用"), 15000);
  await driver.wait(async () => (await textOf(".diff-workbench")).includes("无记录"), 15000);
  let snapText = await textOf(".diff-workbench");
  for (let i = 0; i < 4 && !/空值|空串|零/.test(snapText); i++) {
    if (!(await buttonEnabled("下一页"))) break;
    const mark = await textOf(".diff-row");
    await clickText("下一页");
    await driver.wait(async () => (await textOf(".diff-row")) !== mark, 10000);
    snapText += await textOf(".diff-workbench");
  }
  assert.match(snapText, /空值|空串|零/);
  assert.match(snapText, /无记录/);
  await driver.executeScript(`
    const box = document.querySelector(".diff-row input[type='checkbox']");
    if (box && !box.checked) box.click();
  `);
  await driver.wait(async () => /已选 [1-9]/.test(await textOf(".diff-workbench")), 10000);
  await clickText("启动重放");
  await driver.wait(async () => (await textOf('[role="alert"]')).includes("快照模式不能启动重放"), 10000);
  await clickText("试用歧义差异");
  await driver.wait(async () => (await driver.findElement(By.css('[role="status"]')).getText()).includes("歧义差异试用"), 15000);
  await driver.wait(async () => (await textOf(".diff-workbench")).includes("歧义"), 15000);
  await driver.executeScript(`
    const rows = [...document.querySelectorAll(".diff-row")];
    const row = rows.find(item => item.textContent.includes("歧义")) ?? rows[0];
    const box = row?.querySelector("input[type='checkbox']");
    if (box && !box.checked) box.click();
  `);
  await driver.wait(async () => /已选 [1-9]/.test(await textOf(".diff-workbench")), 10000);
  await clickText("启动重放");
  await driver.wait(async () => (await textOf('[role="alert"]')).includes("歧义"), 10000);

  // D6-11: 案例库与修复对照（保存已复验案例 -> B / 全修复 C / 局部修复 C -> 缺原件快速验证与重绑）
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
      if (!select) throw new Error("missing candidate select");
      select.value = arguments[0];
      select.dispatchEvent(new Event("change", { bubbles: true }));
    `, value);
  };
  await pickCandidate("defect_b");
  await clickText("完整修复验证");
  await driver.wait(async () => (await textOf(".verify-combined")).includes("原问题仍在"), 30000);

  await pickCandidate("partial_c");
  await clickText("完整修复验证");
  await driver.wait(async () => (await textOf(".verify-combined")).includes("全量发现新错误"), 30000);
  assert.match(await textOf(".verify-quick"), /快速通过/);
  assert.match(await textOf(".verify-other-diffs"), /其他差异：[1-9]/);
  await driver.executeScript("document.querySelector('.case-library').scrollIntoView({block:'start'})");
  const casePng = Buffer.from(await driver.takeScreenshot(), "base64");
  writeFileSync(resolve(out, "window.png"), casePng);
  writeFileSync(resolve(out, "D6-11.png"), casePng);
  console.log("WebView2", casePng.readUInt32BE(16), casePng.readUInt32BE(20));

  await pickCandidate("fixed_c");
  await clickText("完整修复验证");
  await driver.wait(async () => (await textOf(".verify-combined")).includes("完整回归通过"), 30000);

  await clickText("模拟原件缺失");
  await driver.wait(async () => (await textOf(".case-library")).includes("重新绑定原件"), 10000);
  await clickText("精简快速验证");
  await driver.wait(async () => (await textOf(".verify-combined")).includes("快速通过（全量未运行）"), 30000);
  const quickResultText = await textOf(".case-verify-result");
  assert.ok(!quickResultText.includes("完整通过") && !quickResultText.includes("完整回归通过"), quickResultText);
  await clickText("重新绑定原件");
  await driver.wait(async () => (await textOf(".case-library")).includes("原件已绑定"), 10000);

  // D6-12: 历史报告与导出确认（默认遮盖、冲突不覆盖、换目录两份可读、缺制品定位且不可复跑）
  await clickText("历史报告与导出");
  await driver.wait(async () => (await textOf(".report-center")).includes("默认导出仅包含脱敏"), 15000);
  assert.match(await textOf(".report-masked"), /敏感业务键/);
  await clickText("导出离线报告");
  await driver.wait(async () => (await textOf(".exported-reports")).includes("exports/export_a/s1_report"), 15000);
  await clickText("导出离线报告");
  await driver.wait(async () => (await textOf('[role="alert"]')).includes("拒绝覆盖"), 10000);
  await driver.executeScript(`
    const input = document.querySelector(".report-export-bar input");
    const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set;
    setter.call(input, "export_b");
    input.dispatchEvent(new Event("input", { bubbles: true }));
  `);
  await clickText("导出离线报告");
  await driver.wait(async () => (await textOf(".exported-reports")).includes("exports/export_b/s1_report"), 15000);
  await driver.executeScript("document.querySelectorAll('.exported-reports button')[0]?.click()");
  await driver.wait(async () => (await textOf(".local-report-summary")).includes("exports/export_a") && (await textOf(".local-report-summary")).includes("HTML 可读"), 10000);
  await driver.executeScript("document.querySelectorAll('.exported-reports button')[1]?.click()");
  await driver.wait(async () => (await textOf(".local-report-summary")).includes("exports/export_b") && (await textOf(".local-report-summary")).includes("HTML 可读"), 10000);
  await clickText("模拟差异制品缺失");
  await driver.wait(async () => (await textOf(".report-missing")).includes("缺失差异库制品"), 10000);
  assert.match(await textOf(".report-replay"), /不可复跑/);
  await driver.executeScript("document.querySelector('.report-center').scrollIntoView({block:'start'})");
  const reportPng = Buffer.from(await driver.takeScreenshot(), "base64");
  writeFileSync(resolve(out, "window.png"), reportPng);
  writeFileSync(resolve(out, "D6-12.png"), reportPng);
  console.log("WebView2", reportPng.readUInt32BE(16), reportPng.readUInt32BE(20));

  // 左侧工作流导航点击验证（自动打开未展开的脱敏与分享面板）
  await driver.executeScript(`
    const link = [...document.querySelectorAll(".sidebar-nav a")].find(a => a.textContent.includes("脱敏与分享"));
    link?.click();
  `);
  await driver.wait(until.elementLocated(By.css(".sanitize-center")), 10000);

  // 设置中自由切换中英文与跟随系统，并核验英文模式下全工作台无残留中文
  await clickText("设置");
  await driver.wait(until.elementLocated(By.css('[role="dialog"]')), 10000);
  await driver.executeScript(`document.querySelector('input[name="app-locale"][value="en-US"]')?.click()`);
  await driver.wait(async () => (await textOf('[role="dialog"]')).includes("Interface Language"), 10000);
  assert.match(await textOf(".history h2"), /Run History/);
  await clickText("Close");
  const enWorkspaceText = await textOf(".workspace-main");
  const strayCjk = enWorkspaceText.match(/[\u4e00-\u9fff]+/g) ?? [];
  assert.deepEqual(strayCjk, [], `英文模式下工作台仍存在中文残留: ${strayCjk.join(", ")}`);
  await clickText("Settings");
  await driver.wait(until.elementLocated(By.css('[role="dialog"]')), 10000);
  await driver.executeScript(`document.querySelector('input[name="app-locale"][value="system"]')?.click()`);
  await driver.wait(async () => (await textOf('[role="dialog"]')).includes("界面语言"), 10000);
  assert.match(await textOf(".history h2"), /运行历史/);
  await clickText("关闭");
  } catch (err) {
    const body = await driver.findElement(By.css("main")).getText().catch(() => "");
    throw new Error(`${err instanceof Error ? err.message : err}\n${body}`);
  }
  await driver.quit();
  driver = undefined;
  for (let i = 0; i < 20 && instances().length; i++) await delay(250);
  assert.equal(instances().length, 0, "桌面应用未退出");
  assert.deepEqual(readdirSync(cwd), []);
} finally {
  await driver?.quit().catch(() => {});
  server.kill();
}
