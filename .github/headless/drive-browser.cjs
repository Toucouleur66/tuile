// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright lapoule.dev
//
// Opens the page wasm-bindgen-test-runner serves (NO_HEADLESS=1) in headless
// Chromium and waits for its verdict: for a runner with no browser installed
// and no WebDriver to match, Chromium and its driver both come from npm.
//
// CHROME_PATH names a browser the runner has instead: a GitHub-hosted
// runner's Chrome, whose headless mode has WebGPU, which the npm build's
// headless shell has not. It is launched with the page's flags alone.
const puppeteer = require("puppeteer-core");
const installed = process.env.CHROME_PATH;
const chromium = installed
  ? { args: [], executablePath: async () => installed }
  : require("@sparticuz/chromium");

(async () => {
  // The page's own flags beside Chromium's, space-separated: a GPU drawn in
  // software, for a page that asks WebGPU for an adapter. A flag given here
  // replaces Chromium's of the same name — Chromium reads one value of a
  // switch, the last — except the feature lists, which are joined.
  const extra = (process.env.CHROMIUM_FLAGS || "").split(" ").filter((f) => f);
  const name = (flag) => flag.split("=")[0];
  const lists = new Set(["--enable-features", "--disable-features"]);
  const joined = new Map();
  const given = new Map();
  for (const flag of extra) {
    if (lists.has(name(flag))) {
      joined.set(name(flag), [...(joined.get(name(flag)) || []), flag.slice(name(flag).length + 1)]);
    } else {
      given.set(name(flag), flag);
    }
  }
  if (extra.length) {
    // A GPU is asked for: none of Chromium's flags that turn it off.
    given.set("--disable-gpu", null);
    given.set("--single-process", null);
  }
  const args = [];
  for (const flag of chromium.args) {
    if (lists.has(name(flag))) {
      joined.set(name(flag), [flag.slice(name(flag).length + 1), ...(joined.get(name(flag)) || [])]);
    } else if (!given.has(name(flag))) {
      args.push(flag);
    }
  }
  for (const flag of given.values()) {
    if (flag) args.push(flag);
  }
  for (const [list, values] of joined) {
    args.push(`${list}=${values.join(",").split(",").filter((v) => v).join(",")}`);
  }
  console.log(`flags: ${args.join(" ")}`);
  const browser = await puppeteer.launch({
    args,
    executablePath: await chromium.executablePath(),
    headless: true,
    // The browser's own stderr, for a page whose GPU is in question.
    dumpio: process.env.TUILE_BROWSER_LOG === "1",
  });
  const page = await browser.newPage();
  page.on("console", (message) => console.log(`console: ${message.text()}`));
  page.on("pageerror", (error) => console.log(`page error: ${error}`));
  await page.goto(process.argv[2]);
  console.log(`user agent: ${await browser.userAgent()}`);
  // The runner's output element may be hidden: read its text, not what shows.
  const verdict = () => /test result: (ok|FAILED)/.test(document.body.textContent);
  await page.waitForFunction(verdict, { timeout: 120000 }).catch(() => {});
  const text = await page.evaluate(() => document.body.textContent);
  console.log(text);
  const ok = /test result: ok/.test(text);
  if (!ok && extra.length) {
    // What the browser says of its GPU, for a page that found none.
    const gpu = await browser.newPage();
    await gpu.goto("chrome://gpu").catch(() => {});
    await new Promise((done) => setTimeout(done, 3000));
    const said = await gpu.evaluate(() => document.body.innerText).catch((e) => `${e}`);
    console.log(`chrome://gpu:\n${said}`);
  }
  await browser.close();
  process.exit(ok ? 0 : 1);
})().catch((error) => {
  console.error(error);
  process.exit(1);
});
