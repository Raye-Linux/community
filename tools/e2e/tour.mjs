// Screenshot tour of every main view against a running bench (harness.py ... -- hold).
//   node tour.mjs CONTEXT.json LABEL [step-name ...]
// Writes OUT/tour/LABEL/*.png plus layout checks in OUT/tour/LABEL/checks.json.
import fs from 'node:fs';
import os from 'node:os';
import { createRequire } from 'node:module';

const require = createRequire(`${process.env.E2E_NODE_MODULES || `${os.homedir()}/.cache/raye-dev/e2e`}/`);
const { chromium } = require('playwright');

const ctx = JSON.parse(fs.readFileSync(process.argv[2], 'utf8'));
const label = process.argv[3] || 'after';
const only = new Set(process.argv.slice(4));
const dir = `${ctx.out}/tour/${label}`;
fs.mkdirSync(dir, { recursive: true });
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const enc = encodeURIComponent;
const space = enc(`#raye-linux:${ctx.domain}`);
const roomPath = (id) => `${ctx.origin}/cinny/#/${space}/${enc(id)}`;
const mx = `${ctx.origin}/_matrix/client/v3`;
const checks = {};

async function send(user, roomId, body) {
  const txn = `t${Date.now()}${Math.random().toString(36).slice(2)}`;
  await fetch(`${mx}/rooms/${enc(roomId)}/send/m.room.message/${txn}`, {
    method: 'PUT',
    headers: { Authorization: `Bearer ${user.access_token}`, 'content-type': 'application/json' },
    body: JSON.stringify({ msgtype: 'm.text', body }),
  });
}

async function client(browser, user, { viewport = { width: 1440, height: 900 }, scale = 1, theme = 'dark-theme', path } = {}) {
  const context = await browser.newContext({ viewport, deviceScaleFactor: scale, permissions: ['microphone', 'camera'] });
  await context.addCookies([{ name: 'raye_community', value: user.cookie, domain: '127.0.0.1', path: '/', httpOnly: true, sameSite: 'Strict' }]);
  await context.addInitScript(([u, origin, th]) => {
    if (sessionStorage.getItem('raye-e2e-init')) return;
    sessionStorage.setItem('raye-e2e-init', '1');
    localStorage.setItem('cinny_access_token', u.access_token);
    localStorage.setItem('cinny_device_id', u.device_id);
    localStorage.setItem('cinny_user_id', u.user_id);
    localStorage.setItem('cinny_hs_base_url', origin);
    if (th) {
      const s = JSON.parse(localStorage.getItem('settings') || '{}');
      localStorage.setItem('settings', JSON.stringify({ ...s, useSystemTheme: false, themeId: th }));
    }
  }, [user, ctx.origin, theme]);
  const page = await context.newPage();
  page.on('pageerror', (e) => console.log(user.name, 'pageerror', e.message.slice(0, 200)));
  await page.goto(path ?? roomPath(ctx.rooms.general));
  await page.waitForSelector('[data-testid=server-header], [data-testid=friends-view]', { timeout: 90000 }).catch(() => undefined);
  await sleep(2500);
  return { page, context };
}

async function shot(c, name) {
  await sleep(700);
  await c.page.screenshot({ path: `${dir}/${name}.png` });
  checks[name] = await c.page.evaluate(() => {
    const vw = window.innerWidth;
    const vh = window.innerHeight;
    const off = [...document.querySelectorAll('button, [role=button], input, textarea')]
      .map((e) => e.getBoundingClientRect())
      .filter((r) => r.width && r.height && (r.right > vw + 1 || r.bottom > vh + 1 || r.x < -1)).length;
    const composer = document.querySelector('[data-slate-editor]')?.getBoundingClientRect();
    return {
      horizontal_overflow: document.documentElement.scrollWidth > vw + 1,
      controls_outside_viewport: off,
      composer_visible: composer ? composer.bottom <= vh + 1 && composer.height > 0 : null,
      legacy_overlays: ['#rds-dock', '#rds-dm-overlay', '#rds-call-stage'].filter((s) => document.querySelector(s)).length,
    };
  });
  console.log(name, JSON.stringify(checks[name]));
}

async function revealVoice(c, roomId) {
  const sel = `[data-testid=voice-channel][data-room="${roomId}"] button`;
  for (let i = 0; i < 40; i += 1) {
    if (await c.page.locator(sel).count()) return sel;
    const h = await c.page.locator('[data-testid=server-header]').boundingBox();
    await c.page.mouse.move(h.x + 40, h.y + 200);
    await c.page.mouse.wheel(0, 600);
    await sleep(300);
  }
  throw new Error('voice channel not rendered');
}

async function fresh(c, path) {
  await c.page.goto('about:blank');
  await c.page.goto(path ?? roomPath(ctx.rooms.general));
  await c.page.waitForSelector('[data-testid=server-header], [data-testid=friends-view]', { timeout: 60000 }).catch(() => undefined);
  await sleep(1500);
}

const want = (n) => only.size === 0 || only.has(n);
const step = async (n, fn) => {
  if (!want(n)) return;
  try {
    await fn();
  } catch (e) {
    console.log(n, 'FAILED', e.message.slice(0, 300));
    checks[n] = { error: e.message.slice(0, 300) };
  }
};

const browser = await chromium.launch({
  args: ['--use-fake-ui-for-media-stream', '--use-fake-device-for-media-stream', '--autoplay-policy=no-user-gesture-required',
    '--disable-gpu', '--auto-select-desktop-capture-source=Entire screen', '--enable-usermedia-screen-capturing'],
});
const [admin, u1, u2, u3] = ctx.users;
const voice = ctx.rooms['voice-general'];
try {
  if (!process.env.TOUR_NO_SEED && want('seed')) {
    const lines = [
      [u1, 'Hey everyone, the 1.0 ISO boots fine on my ThinkPad.'],
      [u1, 'Wi-Fi works out of the box too.'],
      [u2, 'Nice! Did you try the KDE Plasma session on Wayland?'],
      [admin, 'Thanks for testing. Please report anything odd in #support.'],
      [u3, '```bash\nsudo raye-update --check\n```'],
      [u1, '**Yes**, Wayland is the default and screen sharing works through PipeWire.'],
    ];
    for (const [u, b] of lines) await send(u, ctx.rooms.general, b);
  }

  // Someone already in the voice channel, with a camera on.
  let peer;
  if (['voice', 'video', 'screen', 'participant-menu', 'text-connected'].some(want)) {
    peer = await client(browser, u2, { path: roomPath(voice) });
    await peer.page.click(await revealVoice(peer, voice));
    await sleep(2500);
    await peer.page.click('[data-testid=voice-connected] button[aria-label="Camera"]').catch(() => undefined);
  }

  const a = await client(browser, admin);
  await step('text-admin', () => shot(a, 'text-admin'));
  await step('channel-menu', async () => {
    await fresh(a);
    await a.page.getByText('general', { exact: true }).first().click({ button: 'right' });
    await shot(a, 'channel-menu');
    await a.page.keyboard.press('Escape');
  });
  await step('server-menu', async () => {
    await fresh(a);
    await a.page.click('[data-testid=server-header]');
    await shot(a, 'server-menu');
    await a.page.keyboard.press('Escape');
  });
  await step('create-channel', async () => {
    await fresh(a);
    await a.page.locator('[data-testid=category-plus]').first().click();
    await shot(a, 'create-channel');
    await a.page.keyboard.press('Escape');
  });
  await step('profile', async () => {
    await fresh(a);
    await a.page.locator('[data-message-id] button[data-user-id]').first().click();
    await shot(a, 'profile');
    await a.page.keyboard.press('Escape');
  });
  await step('voice', async () => {
    await fresh(a);
    await a.page.click(await revealVoice(a, voice));
    await sleep(4000);
    await shot(a, 'voice');
  });
  await step('video', async () => {
    await a.page.click('[data-testid=voice-connected] button[aria-label="Camera"]');
    await sleep(3000);
    await shot(a, 'video');
  });
  await step('screen', async () => {
    await a.page.click('[data-testid=voice-connected] button[aria-label="Share your screen"]');
    await sleep(3000);
    await shot(a, 'screen');
  });
  await step('participant-menu', async () => {
    await a.page.locator('[data-testid=voice-participant]').last().click({ button: 'right' });
    await shot(a, 'participant-menu');
    await a.page.keyboard.press('Escape');
  });
  await step('text-connected', async () => {
    await a.page.goto(roomPath(ctx.rooms.general));
    await sleep(2500);
    await shot(a, 'text-connected');
  });
  await step('friends', async () => {
    await a.page.goto(`${ctx.origin}/cinny/#/direct/friends/`);
    await sleep(3000);
    await shot(a, 'friends');
  });
  await step('user-settings', async () => {
    await fresh(a);
    await a.page.click('[data-testid=user-profile-bar] [data-testid=open-settings]');
    await shot(a, 'user-settings');
    await a.page.keyboard.press('Escape');
  });
  await step('status-menu', async () => {
    await fresh(a);
    await a.page.click('[data-testid=status-button]');
    await shot(a, 'status-menu');
    await a.page.keyboard.press('Escape');
  });
  await step('voice-settings', async () => {
    await fresh(a);
    await a.page.click('[data-testid=open-settings]');
    await a.page.getByText('Voice & Video', { exact: true }).click();
    await shot(a, 'voice-settings');
    await a.page.getByText('P2P & Network', { exact: true }).click();
    await shot(a, 'network-settings');
  });
  await step('server-settings', async () => {
    await fresh(a);
    await a.page.click('[data-testid=server-header]');
    await a.page.click('[data-testid=menu-server-settings]');
    await shot(a, 'server-settings');
    await a.page.click('[data-testid=server-page-roles]');
    await shot(a, 'roles');
    await a.page.click('[data-testid=server-page-members]');
    await shot(a, 'server-members');
    await a.page.keyboard.press('Escape');
  });
  await a.context.close();
  if (peer) await peer.context.close();

  await step('text-member', async () => {
    const m = await client(browser, u1);
    await shot(m, 'text-member');
    await m.page.click('[data-testid=server-header]');
    await shot(m, 'server-menu-member');
    await m.context.close();
  });
  await step('raye-plus', async () => {
    const m = await client(browser, u1);
    await m.page.click('[data-testid=server-header]');
    await shot(m, 'spark-menu');
    await m.page.keyboard.press('Escape');
    await fresh(m);
    await m.page.click('[data-testid=open-settings]');
    await m.page.getByText('Raye Plus', { exact: true }).first().click();
    await shot(m, 'raye-plus');
    await m.context.close();
  });
  await step('light', async () => {
    const m = await client(browser, u1, { theme: 'light-theme' });
    await shot(m, 'light');
    await m.context.close();
  });
  for (const [name, viewport, scale] of [['small-1100', { width: 1100, height: 720 }, 1], ['small-1366-125', { width: 1093, height: 614 }, 1.25], ['mobile', { width: 390, height: 844 }, 2]]) {
    await step(name, async () => {
      const m = await client(browser, u1, { viewport, scale });
      await shot(m, name);
      await m.context.close();
    });
  }
} finally {
  fs.writeFileSync(`${dir}/checks.json`, JSON.stringify(checks, null, 1));
  await browser.close();
}
