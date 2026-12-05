// Tests for role and badge display in web/app.js:
// - beside a name (messages and sidebar): only the single highest role/badge,
//   never rendering "Raye Team" or "Moderator" twice;
// - opened profile dialog: every distinct role/badge in explicit highest-first
//   order, deduplicated;
// - badges never grant moderation UI permissions.
"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const APP_JS_PATH = path.join(__dirname, "app.js");

class FakeNode {
  constructor(tag, text = null) {
    this.tagName = tag ? tag.toUpperCase() : "#TEXT";
    this.nodeType = tag ? 1 : 3;
    this._text = text === null ? "" : String(text);
    this.children = [];
    this.attrs = {};
    this.listeners = new Map();
    this.className = "";
    this.style = {};
    this.value = "";
    this.disabled = false;
    this.hidden = false;
    this.scrollTop = 0;
    this.scrollHeight = 0;
    this.clientHeight = 100;
    this.parent = null;
  }

  get textContent() {
    if (this.nodeType === 3) return this._text;
    return this.children.map((c) => c.textContent).join("");
  }

  set textContent(v) {
    this._text = String(v);
    this.children = [];
  }

  setAttribute(k, v) {
    this.attrs[k] = String(v);
    if (k === "class") this.className = String(v);
  }

  getAttribute(k) {
    return Object.prototype.hasOwnProperty.call(this.attrs, k) ? this.attrs[k] : null;
  }

  addEventListener(type, fn) {
    if (!this.listeners.has(type)) this.listeners.set(type, []);
    this.listeners.get(type).push(fn);
  }

  dispatch(type, ev = {}) {
    for (const fn of this.listeners.get(type) || []) fn(ev);
  }

  append(...nodes) {
    for (const n of nodes) {
      const child = typeof n === "string" ? new FakeNode(null, n) : n;
      child.parent = this;
      this.children.push(child);
    }
  }

  replaceChildren(...nodes) {
    this.children = [];
    this.append(...nodes);
  }

  remove() {
    if (!this.parent) return;
    this.parent.children = this.parent.children.filter((c) => c !== this);
    this.parent = null;
  }

  showModal() {
    this.open = true;
  }

  close() {
    this.open = false;
    this.dispatch("close");
  }

  focus() {}
  requestSubmit() {}

  findAll(pred, acc = []) {
    if (this.nodeType === 1 && pred(this)) acc.push(this);
    for (const c of this.children) c.findAll(pred, acc);
    return acc;
  }

  find(pred) {
    return this.findAll(pred)[0] || null;
  }
}

function hasClass(node, cls) {
  return node.className.split(/\s+/).includes(cls);
}

function chipTexts(container) {
  return container
    .findAll((n) => n.tagName === "SPAN" && (hasClass(n, "role") || hasClass(n, "badge")))
    .map((n) => n.textContent);
}

async function flush() {
  for (let i = 0; i < 12; i++) await new Promise((r) => setImmediate(r));
}

async function bootApp({ lang = "en-CA", me, messages = [], users = {} }) {
  const body = new FakeNode("body");
  const appRoot = new FakeNode("div");
  appRoot.setAttribute("id", "app");
  body.append(appRoot);

  const document = {
    title: "",
    body,
    getElementById: (id) => (id === "app" ? appRoot : null),
    createElement: (tag) => new FakeNode(tag),
    createTextNode: (text) => new FakeNode(null, text),
  };

  const routes = {
    "/api/me": me,
    "/api/channels": [{ id: 1, slug: "general", name: "general", topic: "General", read_only: false }],
    "/api/friends": { friends: [], incoming: [], outgoing: [] },
    "/api/channels/1/messages": { messages, more: false },
  };

  const fetch = async (url) => {
    if (url.startsWith("/api/users/")) {
      const id = url.slice("/api/users/".length);
      if (users[id]) return { ok: true, status: 200, json: async () => users[id] };
      return { ok: false, status: 404, json: async () => ({ error: "not_found" }) };
    }
    if (Object.prototype.hasOwnProperty.call(routes, url)) {
      return { ok: true, status: 200, json: async () => routes[url] };
    }
    return { ok: false, status: 404, json: async () => ({ error: "not_found" }) };
  };

  class FakeWebSocket {
    addEventListener() {}
    close() {}
  }

  const context = vm.createContext({
    document,
    navigator: { language: lang },
    location: { protocol: "https:", host: "community.rayelinux.com", pathname: "/", search: "", hash: "", href: "" },
    history: { replaceState() {} },
    sessionStorage: { getItem: () => null, removeItem() {} },
    URLSearchParams,
    Date,
    Map,
    Set,
    Math,
    Object,
    JSON,
    Error,
    encodeURIComponent,
    setTimeout: () => 0,
    clearTimeout() {},
    fetch,
    WebSocket: FakeWebSocket,
  });

  vm.runInContext(fs.readFileSync(APP_JS_PATH, "utf8"), context, { filename: "web/app.js" });
  await flush();
  return { appRoot, body };
}

function makeMessage(id, author, body = "hello") {
  return {
    id,
    channel_id: 1,
    author,
    body,
    created_at: "2026-12-05T10:00:00Z",
  };
}

test("beside a message author name, only the single highest role or badge is shown without duplication", async () => {
  const { appRoot } = await bootApp({
    lang: "en-CA",
    me: { id: "u-me", name: "Viewer", role: "member", badges: [], csrf: "tok" },
    messages: [
      makeMessage(1, { id: "u-staff", name: "Alex", role: "staff", badges: ["raye-team", "developer", "og-tester"] }),
      makeMessage(2, { id: "u-mod", name: "Sam", role: "moderator", badges: ["moderator", "beta-tester"] }),
      makeMessage(3, { id: "u-dev", name: "Jo", role: "member", badges: ["beta-tester", "translator", "developer"] }),
      makeMessage(4, { id: "u-og", name: "Pat", role: "member", badges: ["beta-tester", "og-tester"] }),
      makeMessage(5, { id: "u-plain", name: "Kim", role: "member", badges: [] }),
      makeMessage(6, { id: "u-admin", name: "Root", role: "admin", badges: ["raye-team", "moderator", "developer"] }),
      makeMessage(7, { id: "u-dirty", name: "Max", role: "member", badges: ["<b>xss</b>", "unknown", "designer"] }),
    ],
  });

  const articles = appRoot.findAll((n) => n.tagName === "ARTICLE" && hasClass(n, "msg"));
  assert.equal(articles.length, 7);

  const byId = new Map(articles.map((a) => [a.getAttribute("data-id"), a.find((n) => hasClass(n, "meta"))]));
  assert.deepEqual(chipTexts(byId.get("1")), ["Raye Team"], "staff + raye-team + badges shows only Raye Team once");
  assert.deepEqual(chipTexts(byId.get("2")), ["Moderator"], "moderator + moderator badge shows only Moderator once");
  assert.deepEqual(chipTexts(byId.get("3")), ["Developer"], "member with multiple badges shows only highest badge");
  assert.deepEqual(chipTexts(byId.get("4")), ["OG Tester"], "og-tester outranks beta-tester");
  assert.deepEqual(chipTexts(byId.get("5")), [], "plain member shows no chip beside name");
  assert.deepEqual(chipTexts(byId.get("6")), ["Admin"], "admin outranks staff and all badges");
  assert.deepEqual(chipTexts(byId.get("7")), ["Designer"], "unknown/markup badges are ignored");
});

test("opening a profile shows all distinct roles and badges in explicit highest-first order without repeating Raye Team", async () => {
  const staffUser = {
    id: "u-staff",
    name: "Alex",
    role: "staff",
    badges: ["og-tester", "raye-team", "translator", "developer"],
    member_since: "2026-11-01T00:00:00Z",
    friend: "none",
  };
  const plainUser = {
    id: "u-plain",
    name: "Kim",
    role: "member",
    badges: [],
    member_since: "2026-11-15T00:00:00Z",
    friend: "none",
  };
  const { appRoot, body } = await bootApp({
    lang: "en-CA",
    me: { id: "u-me", name: "Viewer", role: "member", badges: [], csrf: "tok" },
    messages: [
      makeMessage(1, { id: staffUser.id, name: staffUser.name, role: staffUser.role, badges: staffUser.badges }),
      makeMessage(2, { id: plainUser.id, name: plainUser.name, role: plainUser.role, badges: plainUser.badges }),
    ],
    users: { [staffUser.id]: staffUser, [plainUser.id]: plainUser },
  });

  // Open staff profile
  const staffBtn = appRoot.findAll((n) => n.tagName === "BUTTON" && hasClass(n, "author"))[0];
  staffBtn.dispatch("click");
  await flush();

  const dialogs = body.findAll((n) => n.tagName === "DIALOG");
  assert.equal(dialogs.length, 1);
  const staffDialog = dialogs[0];
  assert.deepEqual(
    chipTexts(staffDialog),
    ["Raye Team", "Developer", "Translator", "OG Tester"],
    "profile lists every distinct role and badge in highest-first order, deduplicating staff/raye-team",
  );
  const sub = staffDialog.find((n) => n.tagName === "P" && hasClass(n, "sub"));
  assert.ok(!sub.textContent.includes("Raye Team"), "subtitle does not repeat Raye Team when already shown as a chip");
  staffDialog.close();

  // Open plain member profile
  const plainBtn = appRoot.findAll((n) => n.tagName === "BUTTON" && hasClass(n, "author"))[1];
  plainBtn.dispatch("click");
  await flush();

  const plainDialog = body.find((n) => n.tagName === "DIALOG");
  assert.deepEqual(chipTexts(plainDialog), [], "plain member profile has no elevated role chips");
  const plainSub = plainDialog.find((n) => n.tagName === "P" && hasClass(n, "sub"));
  assert.ok(plainSub.textContent.includes("Member"), "plain member profile still shows Member in subtitle");
});

test("French locale keeps Raye Team deduplicated and orders translated chips properly", async () => {
  const { appRoot, body } = await bootApp({
    lang: "fr-CA",
    me: { id: "u-me", name: "Moi", role: "member", badges: ["beta-tester", "designer"], csrf: "tok" },
    messages: [
      makeMessage(1, { id: "u-staff", name: "Alex", role: "staff", badges: ["raye-team", "og-tester", "developer"] }),
    ],
    users: {
      "u-staff": {
        id: "u-staff",
        name: "Alex",
        role: "staff",
        badges: ["raye-team", "og-tester", "developer"],
        member_since: "2026-11-01T00:00:00Z",
        friend: "none",
      },
    },
  });

  // Sidebar .me footer shows only the highest badge (Designer, not Beta tester)
  const meBar = appRoot.find((n) => hasClass(n, "me"));
  assert.deepEqual(chipTexts(meBar), ["Designer"]);

  // Message header shows only Raye Team (not Raye Team + Équipe Raye)
  const meta = appRoot.find((n) => hasClass(n, "meta"));
  assert.deepEqual(chipTexts(meta), ["Raye Team"]);

  // Opened profile shows deduplicated French labels in order
  appRoot.find((n) => n.tagName === "BUTTON" && hasClass(n, "author")).dispatch("click");
  await flush();
  const dlg = body.find((n) => n.tagName === "DIALOG");
  assert.deepEqual(chipTexts(dlg), ["Raye Team", "Développeur", "Testeur de la première heure"]);
});

test("badges never grant moderation UI permissions", async () => {
  const { appRoot } = await bootApp({
    lang: "en-CA",
    me: { id: "u-me", name: "FakeMod", role: "member", badges: ["raye-team", "moderator"], csrf: "tok" },
    messages: [],
  });

  const modButtons = appRoot.findAll((n) => n.tagName === "BUTTON" && n.textContent === "Moderation");
  assert.equal(modButtons.length, 0, "a member with moderator/raye-team badges must not get moderation UI");
});

test("web/app.js never introduces unsafe HTML sinks", () => {
  const js = fs.readFileSync(APP_JS_PATH, "utf8");
  for (const sink of ["innerHTML", "outerHTML", "insertAdjacentHTML", "document.write", "eval(", "new Function", "srcdoc"]) {
    assert.ok(!js.includes(sink), `app.js must not contain ${sink}`);
  }
  assert.ok(js.includes("textContent"));
});
