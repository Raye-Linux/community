// Two clients in a voice channel, B turns the camera on: does A receive B's video?
//   node diag-video.mjs CONTEXT.json
import fs from 'node:fs';
import os from 'node:os';
import { createRequire } from 'node:module';

const require = createRequire(`${process.env.E2E_NODE_MODULES || `${os.homedir()}/.cache/raye-dev/e2e`}/`);
const { chromium } = require('playwright');

const ctx = JSON.parse(fs.readFileSync(process.argv[2], 'utf8'));
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const enc = encodeURIComponent;
const voice = ctx.rooms['voice-general'];
const path = `${ctx.origin}/cinny/#/${enc(`#raye-linux:${ctx.domain}`)}/${enc(voice)}`;

async function client(browser, user) {
  const context = await browser.newContext({ viewport: { width: 1280, height: 800 }, permissions: ['microphone', 'camera'] });
  await context.addCookies([{ name: 'raye_community', value: user.cookie, domain: '127.0.0.1', path: '/', httpOnly: true, sameSite: 'Strict' }]);
  await context.addInitScript(([u, origin]) => {
    localStorage.setItem('cinny_access_token', u.access_token);
    localStorage.setItem('cinny_device_id', u.device_id);
    localStorage.setItem('cinny_user_id', u.user_id);
    localStorage.setItem('cinny_hs_base_url', origin);
  }, [user, ctx.origin]);
  const page = await context.newPage();
  page.on('console', (m) => { if (/error|warn/i.test(m.type())) console.log(user.name, m.type(), m.text().slice(0, 200)); });
  await page.goto(path);
  await page.waitForSelector('[data-testid=join-voice]', { timeout: 90000 });
  return page;
}

const probe = (page) => page.evaluate(() => {
  const s = window.rayeVoiceState();
  return {
    status: s.status,
    camera: s.camera,
    links: s.stats,
    people: s.participants.map((p) => ({
      name: p.name, self: !!p.self, video: p.video,
      camTracks: p.camera ? p.camera.getVideoTracks().map((tr) => `${tr.readyState}/${tr.muted ? 'muted' : 'live'}`) : null,
    })),
    linkStats: Object.fromEntries(Object.entries(s.linkStats).map(([k, v]) => [k.slice(0, 6), { state: v.state, in: Math.round(v.inKbps), out: Math.round(v.outKbps) }])),
    tiles: [...document.querySelectorAll('[data-testid=call-tile]')].map((e) => e.getAttribute('data-video')),
    links: window.rayeVoiceLinks ? window.rayeVoiceLinks() : null,
  };
});

const browser = await chromium.launch({ args: ['--use-fake-ui-for-media-stream', '--use-fake-device-for-media-stream', '--autoplay-policy=no-user-gesture-required', '--disable-gpu'] });
try {
  const a = await client(browser, ctx.users[3]);
  const b = await client(browser, ctx.users[4]);
  const late = process.argv[3] === 'late';
  if (late) {
    // B is already on camera when A arrives.
    await b.click('[data-testid=join-voice]');
    await sleep(4000);
    await b.click('[data-testid=voice-connected] button[aria-label="Camera"]');
    await sleep(3000);
    await a.click('[data-testid=join-voice]');
    await sleep(8000);
  } else {
    await a.click('[data-testid=join-voice]');
    await b.click('[data-testid=join-voice]');
    await sleep(6000);
    console.log('joined A', JSON.stringify(await probe(a)));
    await b.click('[data-testid=voice-connected] button[aria-label="Camera"]');
    await sleep(8000);
  }
  console.log('after camera A', JSON.stringify(await probe(a)));
  console.log('after camera B', JSON.stringify(await probe(b)));
} finally {
  await browser.close();
}
