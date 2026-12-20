const { readFileSync } = require('node:fs');
const [url, auth, budget] = JSON.parse(readFileSync(0, 'utf8'));
const origin = new URL(url).origin;
const limit = 8 * 1024 * 1024;
const allowed = new Set(['document', 'script', 'xhr', 'fetch', 'stylesheet']);
let remaining = 32 * 1024 * 1024;
let requests = 100;
const controller = new AbortController();

async function serve(route) {
  const request = route.request();
  const target = new URL(request.url());
  if (!['https:', 'http:'].includes(target.protocol) || target.origin !== origin ||
      target.username || target.password || request.method() !== 'GET' ||
      !allowed.has(request.resourceType()) || --requests < 0 || remaining <= 0) {
    return route.abort();
  }

  // Never give credentials to Chromium. Fetch independently and reject redirects
  // before a second request can bypass interception.
  const headers = {};
  if (auth) headers.authorization = 'Basic ' + Buffer.from(auth.join(':')).toString('base64');
  const response = await fetch(target, { headers, redirect: 'error', signal: controller.signal });
  const chunks = [];
  let size = 0;
  if (response.body) {
    for await (const chunk of response.body) {
      size += chunk.length;
      remaining -= chunk.length;
      if (size > limit || remaining < 0) return route.abort();
      chunks.push(chunk);
    }
  }
  const outgoing = {};
  for (const name of ['content-type', 'content-security-policy', 'x-content-type-options']) {
    if (response.headers.has(name)) outgoing[name] = response.headers.get(name);
  }
  await route.fulfill({ status: response.status, headers: outgoing, body: Buffer.concat(chunks) });
}

async function render() {
  // Fail closed for browser traffic outside Playwright routing, including loopback.
  const browser = await require('playwright').chromium.launch({
    chromiumSandbox: true,
    args: [
      '--proxy-server=http://127.0.0.1:0',
      '--proxy-bypass-list=<-loopback>',
      '--host-resolver-rules=MAP * ~NOTFOUND',
      '--force-webrtc-ip-handling-policy=disable_non_proxied_udp',
      '--disable-quic',
    ],
    timeout: budget,
  });
  process.exitCode = 1;
  // Leave time for normal browser shutdown before the parent kills the helper.
  const deadline = setTimeout(() => {
    process.exitCode = 3;
    controller.abort();
    browser.close().catch(() => {});
  }, budget - process.uptime() * 1000 - 250);
  try {
    const context = await browser.newContext({ serviceWorkers: 'block', acceptDownloads: false });
    await context.route('**/*', route => serve(route).catch(() => route.abort().catch(() => {})));
    await context.routeWebSocket('**/*', socket => socket.close());
    const page = await context.newPage();
    context.on('page', popup => popup.close().catch(() => {}));
    const response = await page.goto(url, { waitUntil: 'domcontentloaded', timeout: budget });
    if (!response?.ok()) return;
    await page.waitForTimeout(500);
    if (new URL(page.url()).origin !== origin) return;
    const dom = await page.content();
    if (!controller.signal.aborted && Buffer.byteLength(dom) <= limit) {
      process.stdout.write(dom);
      process.exitCode = 0;
    }
  } finally {
    clearTimeout(deadline);
    controller.abort();
    await browser.close();
  }
}

process.exitCode = 2;
render().catch(() => {});
