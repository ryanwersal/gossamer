const limit = 8 * 1024 * 1024;
const allowed = new Set(['document', 'script', 'xhr', 'fetch', 'stylesheet']);
const pending = new Map();
let sequence = 0;
let origin;
const input = process.stdin[Symbol.asyncIterator]();
let rest = Buffer.alloc(0);

async function field(size) {
  const bytes = Buffer.allocUnsafe(size);
  let offset = 0;
  while (offset < size) {
    if (!rest.length) {
      const chunk = await input.next();
      if (chunk.done) throw new Error('closed pipe');
      rest = chunk.value;
    }
    const copied = rest.copy(bytes, offset);
    offset += copied;
    rest = rest.subarray(copied);
  }
  return bytes;
}

async function readFrame() {
  const header = await field((await field(4)).readUInt32BE());
  const body = await field((await field(4)).readUInt32BE());
  return [JSON.parse(header), body];
}

async function responses() {
  while (true) {
    const [[id, status, headers], body] = await readFrame();
    const route = pending.get(id);
    pending.delete(id);
    const action = status ? route.fulfill({ status, headers, body }) : route.abort();
    action.catch(() => {});
  }
}

function send(id, value) {
  process.stdout.write(JSON.stringify([id, value]) + '\n');
}

async function serve(route) {
  const request = route.request();
  const target = new URL(request.url());
  if (process.exitCode !== 1 || target.href.length > 16384 ||
      !['https:', 'http:'].includes(target.protocol) || target.origin !== origin ||
      target.username || target.password || request.method() !== 'GET' ||
      !allowed.has(request.resourceType()) || sequence >= 100) {
    return route.abort();
  }

  pending.set(++sequence, route);
  send(sequence, target.href);
}

async function render() {
  const [[url, budget]] = await readFrame();
  origin = new URL(url).origin;
  responses().catch(() => {});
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
    if (process.exitCode === 1 && Buffer.byteLength(dom) <= limit) {
      send(0, dom);
      process.exitCode = 0;
    }
  } finally {
    clearTimeout(deadline);
    await browser.close();
  }
}

process.exitCode = 2;
render().catch(() => {}).finally(() => process.stdin.destroy());
