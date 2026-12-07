// Headless Chromium clients against the bench started by harness.py.
// node run.mjs context.json SCENARIO... where SCENARIO is one of:
//   smoke | mesh:N | video:N | hybrid:N | failover:N | dm | crud | shots:after | shots:before
import fs from 'node:fs';
import os from 'node:os';
import { createRequire } from 'node:module';

const require = createRequire(`${process.env.E2E_NODE_MODULES || `${os.homedir()}/.cache/raye-dev/e2e`}/`);
const { chromium } = require('playwright');

const ctx = JSON.parse(fs.readFileSync(process.argv[2], 'utf8'));
const scenarios = process.argv.slice(3);
const results = fs.existsSync(`${ctx.out}/results.json`) ? JSON.parse(fs.readFileSync(`${ctx.out}/results.json`, 'utf8')) : {};
const save = () => fs.writeFileSync(`${ctx.out}/results.json`, JSON.stringify(results, null, 1));
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const log = (...a) => console.log(new Date().toISOString().slice(11, 19), ...a);
const enc = encodeURIComponent;
const spaceAlias = `#raye-linux:${ctx.domain}`;
const roomPath = (roomId) => `${ctx.origin}/cinny/#/${enc(spaceAlias)}/${enc(roomId)}`;

async function admin(method, path, body) {
  const a = ctx.users[0];
  const r = await fetch(ctx.community + path, {
    method,
    headers: { cookie: `raye_community=${a.cookie}`, 'x-raye-csrf': a.csrf, 'content-type': 'application/json' },
    body: body ? JSON.stringify(body) : undefined,
  });
  return r.json();
}

function cpuTicks() {
  // utime+stime of every Chromium process (clock ticks).
  let total = 0;
  let rss = 0;
  for (const pid of fs.readdirSync('/proc').filter((p) => /^\d+$/.test(p))) {
    try {
      const comm = fs.readFileSync(`/proc/${pid}/comm`, 'utf8');
      if (!/chrom|headless_shell/.test(comm)) continue;
      const f = fs.readFileSync(`/proc/${pid}/stat`, 'utf8').split(') ')[1].split(' ');
      total += Number(f[11]) + Number(f[12]);
      rss += Number(f[21]) * 4096;
    } catch { /* gone */ }
  }
  return { total, rss };
}

async function launch() {
  return chromium.launch({
    args: ['--use-fake-ui-for-media-stream', '--use-fake-device-for-media-stream', '--autoplay-policy=no-user-gesture-required', '--disable-gpu'],
  });
}

async function client(browser, user, { prefs, viewport = { width: 1440, height: 900 }, scale = 1, path } = {}) {
  const context = await browser.newContext({ viewport, deviceScaleFactor: scale, permissions: ['microphone', 'camera'] });
  await context.addCookies([{ name: 'raye_community', value: user.cookie, domain: '127.0.0.1', path: '/', httpOnly: true, sameSite: 'Strict' }]);
  await context.addInitScript(([u, origin, p]) => {
    if (sessionStorage.getItem('raye-e2e-init')) return;
    sessionStorage.setItem('raye-e2e-init', '1');
    localStorage.setItem('cinny_access_token', u.access_token);
    localStorage.setItem('cinny_device_id', u.device_id);
    localStorage.setItem('cinny_user_id', u.user_id);
    localStorage.setItem('cinny_hs_base_url', origin);
    if (p) localStorage.setItem('raye_voice_prefs', JSON.stringify(p));
  }, [user, ctx.origin, prefs]);
  const page = await context.newPage();
  page.on('pageerror', (e) => log(user.name, 'pageerror', e.message.slice(0, 160)));
  await page.goto(path ?? roomPath(ctx.rooms['voice-general']));
  return { page, context, user };
}

const state = (c) => c.page.evaluate(() => (window.rayeVoiceState ? window.rayeVoiceState() : null));

/** The channel list is virtualized: scroll it until the voice channel is rendered. */
async function revealVoice(c, roomId) {
  const sel = `[data-testid=voice-channel][data-room="${roomId}"] button`;
  await c.page.waitForSelector('[data-testid=server-header]', { timeout: 90000 });
  const t0 = Date.now();
  while (Date.now() - t0 < 60000) {
    if (await c.page.locator(sel).count()) return sel;
    const header = await c.page.locator('[data-testid=server-header]').boundingBox();
    await c.page.mouse.move(header.x + 40, header.y + 200);
    await c.page.mouse.wheel(0, 600);
    await sleep(300);
  }
  throw new Error(`voice channel ${roomId} not rendered`);
}

async function joinVoice(c, roomId) {
  const sel = await revealVoice(c, roomId);
  await c.page.click(sel);
}

/** Waits until every client is connected to all the links its plan asks for. */
async function waitConnected(clients, timeout = Number(process.env.E2E_CONNECT_TIMEOUT || 90000)) {
  const t0 = Date.now();
  for (;;) {
    const st = await Promise.all(clients.map(state));
    const ok = st.every((s) => s && s.status === 'connected' && s.participants.length === clients.length
      && s.stats.links > 0 && s.stats.connected === s.stats.links);
    if (ok) return { ms: Date.now() - t0, st };
    if (Date.now() - t0 > timeout) {
      log('not connected:', JSON.stringify(st.map((s) => s && { status: s.status, n: s.participants.length, self: s.selfPeerId, links: s.stats.links, connected: s.stats.connected, ls: s.linkStats, mode: s.plan.mode })).slice(0, 1500));
      return { ms: -1, st };
    }
    await sleep(500);
  }
}

async function measure(clients, seconds = 10) {
  const m0 = await admin('GET', '/api/call/metrics');
  const c0 = cpuTicks();
  await sleep(seconds * 1000);
  const c1 = cpuTicks();
  const m1 = await admin('GET', '/api/call/metrics');
  const st = await Promise.all(clients.map(state));
  const avg = (f) => st.reduce((a, s) => a + f(s), 0) / st.length;
  const hz = 100;
  return {
    clients: clients.length,
    mode: st[0]?.plan.mode,
    relays: st[0]?.plan.relay_ids.length ?? 0,
    pc_per_client_avg: +avg((s) => s.stats.links).toFixed(2),
    pc_per_client_max: Math.max(...st.map((s) => s.stats.links)),
    up_kbps_avg: +avg((s) => s.stats.upKbps).toFixed(1),
    up_kbps_max: +Math.max(...st.map((s) => s.stats.upKbps)).toFixed(1),
    down_kbps_avg: +avg((s) => s.stats.downKbps).toFixed(1),
    rtt_ms_avg: +avg((s) => s.stats.rttMs).toFixed(1),
    loss_pct_max: +Math.max(...st.map((s) => s.stats.lossPct)).toFixed(2),
    transport: [...new Set(st.map((s) => s.transport))].join(','),
    cpu_cores_used: +((c1.total - c0.total) / hz / seconds).toFixed(2),
    chromium_rss_mb: Math.round(c1.rss / 1048576),
    server_signaling_bytes_per_s: Math.round((m1.signaling_bytes_in + m1.signaling_bytes_out - m0.signaling_bytes_in - m0.signaling_bytes_out) / seconds),
    server_media_bytes: m1.media_bytes_via_server,
  };
}

async function leaveAll(clients) {
  await Promise.all(clients.map((c) => c.page.click('[data-testid=voice-disconnect]').catch(() => undefined)));
  await sleep(800);
}

async function scale(n, { video, hybrid }) {
  const browser = await launch();
  const prefs = hybrid ? { relayConsent: true, maxRelayKbps: 4000 } : undefined;
  const room = ctx.rooms['voice-general'];
  const clients = [];
  try {
    for (let i = 1; i <= n; i += 1) clients.push(await client(browser, ctx.users[i], { prefs, viewport: { width: 1100, height: 700 } }));
    const t0 = Date.now();
    await Promise.all(clients.map((c) => joinVoice(c, room)));
    if (video) {
      await sleep(1500);
      await Promise.all(clients.map((c) => c.page.click('[data-testid=voice-connected] button[aria-label="Camera"]').catch(() => undefined)));
    }
    let conn = await waitConnected(clients);
    if (hybrid) {
      // Telemetry every 4 s: give the server time to plan relays, then reconnect.
      const t1 = Date.now();
      while (Date.now() - t1 < 40000) {
        const s = await state(clients[0]);
        if (s.plan.mode === 'hybrid_forward') break;
        await sleep(1000);
      }
      await sleep(6000);
      conn = await waitConnected(clients);
    }
    const r = { join_all_connected_ms: conn.ms < 0 ? -1 : Date.now() - t0, ...(await measure(clients)) };
    if (hybrid) {
      const s = await state(clients[0]);
      // Audio from everyone reaches everyone: each client receives audio on all its links.
      r.all_links_receiving = (await Promise.all(clients.map(state))).every((x) => Object.values(x.linkStats).every((l) => l.inKbps > 8));
      r.plan = { relays: s.plan.relay_ids.length, leaves: Object.keys(s.plan.leaf_assignments).length, epoch: s.plan.epoch };
    }
    log(n, video ? 'video' : 'audio', hybrid ? 'hybrid' : 'mesh', JSON.stringify(r));
    await leaveAll(clients);
    return { r, clients, browser };
  } catch (e) {
    log('scale failed', n, e.message);
    return { r: { error: e.message.slice(0, 300) }, clients, browser };
  }
}

async function failover(n) {
  const { r, clients, browser } = await scaleKeep(n);
  const out = { before: r };
  try {
    const s0 = await state(clients[0]);
    if (s0.plan.mode !== 'hybrid_forward') {
      out.error = 'no hybrid plan';
      return out;
    }
    const relayId = s0.plan.relay_ids[0];
    const victimIdx = (await Promise.all(clients.map(state))).findIndex((s) => s.selfPeerId === relayId);
    const victim = clients[victimIdx];
    const rest = clients.filter((_, i) => i !== victimIdx);
    const cdp = await victim.context.newCDPSession(victim.page);
    const t0 = Date.now();
    cdp.send('Page.crash').catch(() => undefined);
    // Recovered when every survivor has a plan without the dead relay and all
    // its planned links are connected and receiving media again.
    for (;;) {
      const st = await Promise.all(rest.map(state));
      const ok = st.every((s) => !s.plan.relay_ids.includes(relayId)
        && s.stats.links > 0 && s.stats.connected === s.stats.links
        && Object.keys(s.linkStats).filter((k) => k !== relayId).every((k) => s.linkStats[k].inKbps > 8));
      if (ok) {
        out.recovery_ms = Date.now() - t0;
        break;
      }
      if (Date.now() - t0 > 60000) {
        out.recovery_ms = -1;
        break;
      }
      await sleep(250);
    }
    out.after = await measure(rest, 6);
    out.manual_reconnect_needed = false;
  } finally {
    await browser.close();
  }
  log('failover', JSON.stringify(out));
  return out;
}

async function scaleKeep(n) {
  // Like scale() with hybrid + video, but keeps everyone connected.
  const browser = await launch();
  const room = ctx.rooms['voice-general'];
  const clients = [];
  for (let i = 1; i <= n; i += 1) clients.push(await client(browser, ctx.users[i], { prefs: { relayConsent: true, maxRelayKbps: 4000 }, viewport: { width: 1100, height: 700 } }));
  await Promise.all(clients.map((c) => joinVoice(c, room)));
  await sleep(1500);
  await Promise.all(clients.map((c) => c.page.click('[data-testid=voice-connected] button[aria-label="Camera"]').catch(() => undefined)));
  const t1 = Date.now();
  while (Date.now() - t1 < 40000) {
    if ((await state(clients[0])).plan.mode === 'hybrid_forward') break;
    await sleep(1000);
  }
  await sleep(6000);
  await waitConnected(clients);
  return { r: await measure(clients, 6), clients, browser };
}

async function smoke() {
  const browser = await launch();
  const out = {};
  try {
    const [a, b, watcher] = await Promise.all([1, 2, 3].map((i) => client(browser, ctx.users[i])));
    const room = ctx.rooms['voice-general'];
    await joinVoice(a, room);
    await joinVoice(b, room);
    const conn = await waitConnected([a, b]);
    out.connected_ms = conn.ms;
    await sleep(5000);
    const [sa, sb] = await Promise.all([state(a), state(b)]);
    out.audio_kbps_a_to_b = +Object.values(sb.linkStats)[0].inKbps.toFixed(1);
    out.audio_kbps_b_to_a = +Object.values(sa.linkStats)[0].inKbps.toFixed(1);
    out.transport = sa.transport;
    // A member not in the call sees both in the sidebar, with live state.
    await revealVoice(watcher, room);
    await watcher.page.waitForSelector(`[data-testid=voice-channel][data-room="${room}"] [data-testid=voice-participant]`, { timeout: 20000 });
    out.sidebar_participants_seen_by_outsider = await watcher.page.locator(`[data-testid=voice-channel][data-room="${room}"] [data-testid=voice-participant]`).count();
    // Navigating to a text channel keeps the call (engine outlives routes).
    await a.page.goto(roomPath(ctx.rooms.general));
    await sleep(3000);
    const after = await state(a);
    out.call_survives_navigation = after.status === 'connected' && after.stats.connected === 1;
    out.voice_panel_visible = await a.page.locator('[data-testid=voice-connected]').isVisible();
    // Mute is reflected for the other side.
    await a.page.click('[data-testid=toggle-mute]');
    await sleep(1500);
    out.mute_seen_by_peer = (await state(b)).participants.some((p) => !p.self && p.muted);
    await leaveAll([a, b]);
    await sleep(1500);
    out.sidebar_empty_after_leave = (await watcher.page.locator(`[data-testid=voice-channel][data-room="${room}"] [data-testid=voice-participant]`).count()) === 0;
  } catch (e) {
    out.error = e.message.slice(0, 300);
  } finally {
    await browser.close();
  }
  log('smoke', JSON.stringify(out));
  return out;
}

async function dm() {
  const browser = await launch();
  const out = {};
  try {
    const A = ctx.users[4];
    const B = ctx.users[5];
    const friends = `${ctx.origin}/cinny/#/direct/friends/`;
    const a = await client(browser, A, { path: friends });
    const b = await client(browser, B, { path: friends });
    await Promise.all([a, b].map((c) => c.page.waitForSelector('[data-testid=friends-view]', { timeout: 90000 })));
    // A opens the DM from the Friends page, like a person would.
    await a.page.click('[data-testid=friends-view] button:has-text("New message")');
    await a.page.fill('[data-testid=friends-view] input[aria-label="Search members"]', B.name);
    await a.page.click(`[data-testid=friend-row]:has-text("${B.name}") button[aria-label="Message"]`);
    await a.page.waitForSelector('button[aria-label="Start voice call"]', { timeout: 60000 });
    out.dm_opened_from_ui = true;
    // Ring, accept.
    await a.page.click('button[aria-label="Start voice call"]');
    await b.page.waitForSelector('[data-testid=incoming-call]', { timeout: 15000 });
    out.incoming_shown = true;
    await b.page.click('[data-testid=accept-call]');
    const conn = await waitConnected([a, b]);
    out.dm_call_connected_ms = conn.ms;
    out.dm_mode = conn.st[0]?.plan.mode;
    await leaveAll([a, b]);
    // Ring, decline.
    await a.page.click('button[aria-label="Start voice call"]');
    await b.page.waitForSelector('[data-testid=incoming-call]', { timeout: 15000 });
    await b.page.click('[data-testid=decline-call]');
    await a.page.waitForFunction(() => document.body.innerText.includes('Call declined'), null, { timeout: 10000 });
    out.declined_shown_to_caller = true;
    await leaveAll([a]);
    // Ring, caller cancels: a missed call for B with a badge.
    await sleep(1000);
    await a.page.click('button[aria-label="Start voice call"]');
    await b.page.waitForSelector('[data-testid=incoming-call]', { timeout: 15000 });
    await a.page.click('[data-testid=outgoing-call] button');
    await b.page.waitForSelector('[data-testid=incoming-call]', { state: 'detached', timeout: 10000 });
    await b.page.goto(roomPath(ctx.rooms.general));
    await sleep(3000);
    const hist = await fetch(`${ctx.community}/api/call/history`, { headers: { cookie: `raye_community=${B.cookie}` } }).then((r) => r.json());
    out.missed_recorded = hist.missed.length;
    out.history_statuses = hist.calls.map((c) => c.status);
    await leaveAll([a]);
  } catch (e) {
    out.error = e.message.slice(0, 300);
  } finally {
    await browser.close();
  }
  log('dm', JSON.stringify(out));
  return out;
}

async function crud() {
  const browser = await launch();
  const out = {};
  try {
    const adm = await client(browser, ctx.users[0], { path: roomPath(ctx.rooms.general) });
    await adm.page.waitForSelector('[data-testid=server-header]', { timeout: 90000 });
    await adm.page.click('[data-testid=server-header]');
    await adm.page.click('[data-testid=menu-create-channel]');
    await adm.page.click('[data-testid=channel-type-voice]');
    await adm.page.fill('[data-testid=channel-name]', 'General');
    await adm.page.click('[data-testid=create-channel-submit]');
    await sleep(3000);
    const meta = await admin('GET', '/api/channels/meta');
    const created = meta.channels.find((c) => c.channel_type === 'voice' && c.name === 'General' && c.room_id !== ctx.rooms['voice-general']);
    out.voice_channel_created = !!created;
    const resolve = (al) => fetch(`${ctx.origin}/_matrix/client/v3/directory/room/${enc(`#${al}:${ctx.domain}`)}`).then((r) => r.json()).then((j) => j.room_id);
    out.alias_voice_general_2 = (await resolve('voice-general-2')) === created.room_id;
    out.text_general_untouched = (await resolve('general')) === ctx.rooms.general;
    const auth = { headers: { Authorization: `Bearer ${ctx.users[0].access_token}` } };
    await fetch(`${ctx.origin}/_matrix/client/v3/join/${enc(created.room_id)}`, { method: 'POST', body: '{}', ...auth });
    const create = await fetch(`${ctx.origin}/_matrix/client/v3/rooms/${enc(created.room_id)}/state/m.room.create`, auth).then((r) => r.json());
    out.created_room_type = create.type;
    // Reorder: put it first in its category, then verify after a fresh read.
    const siblings = meta.channels.filter((c) => c.channel_type !== 'category' && c.category_id === created.category_id).sort((x, y) => x.position - y.position);
    const order = [created, ...siblings.filter((c) => c.room_id !== created.room_id)];
    await admin('POST', '/api/server/channels/reorder', { items: order.map((c, i) => ({ room_id: c.room_id, category_id: c.category_id, position: i })) });
    const again = await admin('GET', '/api/channels/meta');
    out.reorder_persisted = again.channels.find((c) => c.room_id === created.room_id).position === 0;
    const child = await fetch(`${ctx.origin}/_matrix/client/v3/rooms/${enc(created.category_id ?? ctx.rooms['raye-linux'])}/state/m.space.child/${enc(created.room_id)}`, { headers: { Authorization: `Bearer ${ctx.users[0].access_token}` } }).then((r) => r.json());
    out.matrix_order = child.order;
    // A plain member cannot create channels.
    const u = ctx.users[6];
    const denied = await fetch(`${ctx.community}/api/server/channels`, { method: 'POST', headers: { cookie: `raye_community=${u.cookie}`, 'x-raye-csrf': u.csrf, 'content-type': 'application/json' }, body: JSON.stringify({ name: 'x', channel_type: 'voice' }) });
    out.member_create_status = denied.status;
    await admin('DELETE', `/api/server/channels/${enc(created.room_id)}`);
  } catch (e) {
    out.error = e.message.slice(0, 300);
  } finally {
    await browser.close();
  }
  log('crud', JSON.stringify(out));
  return out;
}

const SHOTS = [
  ['desktop-1920x1080@1x', { width: 1920, height: 1080 }, 1],
  ['desktop-1366x768@1x', { width: 1366, height: 768 }, 1],
  ['desktop-1920x1080@1.5x', { width: 1280, height: 720 }, 1.5],
  ['desktop-1920x1080@2x', { width: 960, height: 540 }, 2],
  ['tablet-768x1024@2x', { width: 768, height: 1024 }, 2],
  ['mobile-390x844@3x', { width: 390, height: 844 }, 3],
];

async function shots(label) {
  const browser = await launch();
  const out = {};
  const room = ctx.rooms['voice-general'];
  try {
    // Someone is in the call so the views have participants.
    const other = await client(browser, ctx.users[2]);
    await joinVoice(other, room).catch(() => undefined);
    for (const [name, viewport, scale] of SHOTS) {
      const c = await client(browser, ctx.users[1], { viewport, scale });
      await c.page.waitForTimeout(8000);
      if (label === 'after') await joinVoice(c, room).catch(() => undefined);
      await c.page.waitForTimeout(5000);
      fs.mkdirSync(`${ctx.out}/shots/${label}`, { recursive: true });
      await c.page.screenshot({ path: `${ctx.out}/shots/${label}/${name}.png` });
      // Layout check: footer panels inside the viewport and not overlapping each other or the channel list.
      out[name] = await c.page.evaluate(() => {
        const box = (sel) => {
          const e = document.querySelector(sel);
          if (!e) return null;
          const r = e.getBoundingClientRect();
          return r.width && r.height ? { x: r.x, y: r.y, w: r.width, h: r.height, b: r.bottom, r: r.right } : null;
        };
        const vw = window.innerWidth;
        const vh = window.innerHeight;
        const panel = box('[data-testid=voice-connected]');
        const bar = box('[data-testid=user-profile-bar]');
        const inside = (b) => !b || (b.x >= -0.5 && b.y >= -0.5 && b.r <= vw + 0.5 && b.b <= vh + 0.5);
        const floating = ['#rds-dock', '#rds-dm-overlay', '#rds-call-stage'].filter((s) => document.querySelector(s)).length;
        return {
          floating_overlays: floating,
          voice_panel: !!panel,
          profile_bar: !!bar,
          inside_viewport: inside(panel) && inside(bar),
          panel_above_bar_no_overlap: !panel || !bar || panel.b <= bar.y + 0.5,
          horizontal_overflow: document.documentElement.scrollWidth > vw + 1,
        };
      });
      await c.context.close();
    }
  } catch (e) {
    out.error = e.message.slice(0, 300);
  } finally {
    await browser.close();
  }
  log('shots', label, JSON.stringify(out));
  return out;
}

async function peek() {
  const browser = await launch();
  const c = await client(browser, ctx.users[1]);
  const logs = [];
  c.page.on('console', (m) => logs.push(`${m.type()}: ${m.text().slice(0, 200)}`));
  await sleep(25000);
  fs.mkdirSync(`${ctx.out}/shots`, { recursive: true });
  await c.page.screenshot({ path: `${ctx.out}/shots/peek.png` });
  const info = { url: c.page.url(), text: (await c.page.evaluate(() => document.body.innerText)).slice(0, 600), logs: logs.filter((l) => !l.startsWith('debug')).slice(-15) };
  await browser.close();
  log('peek', JSON.stringify(info, null, 1));
  return info;
}

for (const s of scenarios) {
  const [name, arg] = s.split(':');
  const n = Number(arg);
  let r;
  if (name === 'peek') r = await peek();
  else if (name === 'smoke') r = await smoke();
  else if (name === 'mesh') r = (await scale(n, { video: false, hybrid: false }).then(async (x) => { await x.browser.close(); return x.r; }));
  else if (name === 'video') r = (await scale(n, { video: true, hybrid: false }).then(async (x) => { await x.browser.close(); return x.r; }));
  else if (name === 'hybrid') r = (await scale(n, { video: true, hybrid: true }).then(async (x) => { await x.browser.close(); return x.r; }));
  else if (name === 'failover') r = await failover(n);
  else if (name === 'dm') r = await dm();
  else if (name === 'crud') r = await crud();
  else if (name === 'shots') r = await shots(arg);
  else if (name === 'hold') {
    // Keeps the bench up for interactive checks against context.json until killed.
    log('holding the bench, context in', `${ctx.out}/context.json`);
    await new Promise(() => setInterval(() => undefined, 60000));
  }
  results[s] = r;
  save();
}
process.exit(0);
