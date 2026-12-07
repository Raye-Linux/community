// Raye Community, the page. Every element is built with createElement and
// every piece of text people wrote goes in with textContent: nothing anyone
// types is ever read as markup.
"use strict";

(function () {
  const FR = (navigator.language || "en").toLowerCase().startsWith("fr");
  const T = {
    title: ["Raye Community", "Raye Community"],
    beta: ["Beta", "Bêta"],
    welcome: ["The chat of Raye Linux. Talk with other people who use Raye, ask for help, and keep up with the Raye Team.", "Le chat de Raye Linux. Discutez avec d'autres personnes qui utilisent Raye, demandez de l'aide et suivez la Raye Team."],
    signin: ["Sign in with your Raye account", "Se connecter avec son compte Raye"],
    signingIn: ["Signing you in…", "Connexion…"],
    signinFailed: ["Signing in did not work. Try again.", "La connexion n'a pas abouti. Réessayez."],
    retry: ["Try again", "Réessayer"],
    banned: ["You can't use Raye Community right now", "Vous ne pouvez pas utiliser Raye Community pour l'instant"],
    bannedUntil: ["Until {d}.", "Jusqu'au {d}."],
    bannedForever: ["This ban does not end on its own.", "Ce bannissement ne se lève pas tout seul."],
    reason: ["Reason", "Raison"],
    appeal: ["If you think this is a mistake, write to contact@rayelinux.com.", "Si vous pensez que c'est une erreur, écrivez à contact@rayelinux.com."],
    signout: ["Sign out", "Se déconnecter"],
    channels: ["Channels", "Salons"],
    friends: ["Friends", "Amis"],
    requests: ["Friend requests", "Demandes d'amis"],
    sent: ["Sent", "Envoyées"],
    accept: ["Accept", "Accepter"],
    decline: ["Decline", "Refuser"],
    cancel: ["Cancel", "Annuler"],
    findPeople: ["Find people", "Trouver des gens"],
    noFriends: ["No friends yet.", "Pas encore d'amis."],
    online: ["Online", "En ligne"],
    offline: ["Offline", "Hors ligne"],
    connected: ["Live", "En direct"],
    reconnecting: ["Reconnecting…", "Reconnexion…"],
    older: ["Load older messages", "Charger les messages plus anciens"],
    empty: ["No messages yet. Say hello.", "Aucun message pour l'instant. Dites bonjour."],
    write: ["Message #{c}", "Message dans #{c}"],
    send: ["Send", "Envoyer"],
    readOnly: ["Only the Raye Team posts here.", "Seule la Raye Team publie ici."],
    muted: ["You are muted until {d}.", "Vous êtes en sourdine jusqu'au {d}."],
    tooFast: ["Slow down a little.", "Un peu plus lentement."],
    delete: ["Delete", "Supprimer"],
    report: ["Report", "Signaler"],
    reportTitle: ["Report this message", "Signaler ce message"],
    reportWhy: ["What is wrong with it? (optional)", "Qu'est-ce qui ne va pas ? (facultatif)"],
    reported: ["Thanks, the moderators will look at it.", "Merci, les modérateurs vont s'en occuper."],
    already: ["You already reported this message.", "Vous avez déjà signalé ce message."],
    close: ["Close", "Fermer"],
    memberSince: ["Member since {d}", "Membre depuis le {d}"],
    addFriend: ["Add friend", "Ajouter en ami"],
    requested: ["Request sent", "Demande envoyée"],
    removeFriend: ["Remove friend", "Retirer des amis"],
    moderation: ["Moderation", "Modération"],
    mute: ["Mute", "Mettre en sourdine"],
    unmute: ["Unmute", "Retirer la sourdine"],
    ban: ["Ban", "Bannir"],
    unban: ["Unban", "Lever le bannissement"],
    forever: ["for good", "définitivement"],
    reasonShown: ["Reason (the person sees it)", "Raison (la personne la voit)"],
    done: ["Done.", "C'est fait."],
    reports: ["Reports", "Signalements"],
    log: ["Log", "Journal"],
    resolve: ["Resolved", "Traité"],
    dismiss: ["Dismiss", "Classer sans suite"],
    noReports: ["No open reports.", "Aucun signalement ouvert."],
    by: ["by {n}", "par {n}"],
    reportedBy: ["reported by {n}", "signalé par {n}"],
    error: ["Something went wrong. Try again.", "Une erreur est survenue. Réessayez."],
    forbidden: ["You can't do that.", "Vous ne pouvez pas faire ça."],
    roles: { member: ["Member", "Membre"], moderator: ["Moderator", "Modérateur"], staff: ["Raye Team", "Raye Team"], admin: ["Admin", "Admin"] },
    // The badges of the Raye account; an id not listed here is not shown.
    badges: {
      "og-tester": ["OG Tester", "Testeur de la première heure"], "beta-tester": ["Beta tester", "Testeur bêta"],
      translator: ["Translator", "Traducteur"], developer: ["Developer", "Développeur"], moderator: ["Moderator", "Modérateur"],
      designer: ["Designer", "Designer"], "raye-team": ["Raye Team", "Raye Team"],
    },
  };
  const t = (k, vars) => {
    let s = (T[k] || [k, k])[FR ? 1 : 0];
    for (const [a, b] of Object.entries(vars || {})) s = s.split("{" + a + "}").join(b);
    return s;
  };
  const roleName = (r) => (T.roles[r] || [r, r])[FR ? 1 : 0];
  // Explicit display order (highest to lowest); see docs/roles.md.
  // Beside a name only the highest chip is shown; opening a profile shows every
  // distinct chip in this order. Aliasing "raye-team" -> "staff" (and reusing
  // "moderator") collapses duplicate labels between role and badges.
  const DISPLAY_ORDER = ["admin", "staff", "moderator", "developer", "designer", "translator", "og-tester", "beta-tester"];
  const CHIP_ALIAS = { "raye-team": "staff" };
  const AUTHORITY_ROLES = new Set(["admin", "staff", "moderator"]);
  function memberChips(role, badges) {
    const held = new Set();
    if (role && DISPLAY_ORDER.includes(role)) held.add(role);
    for (const raw of badges || []) {
      const id = CHIP_ALIAS[raw] || raw;
      if (DISPLAY_ORDER.includes(id)) held.add(id);
    }
    return DISPLAY_ORDER.filter((id) => held.has(id));
  }
  function chipNode(id) {
    if (AUTHORITY_ROLES.has(id)) return el("span", { class: "role " + id }, roleName(id));
    return el("span", { class: "badge " + id }, T.badges[id][FR ? 1 : 0]);
  }
  function topChipNode(role, badges) {
    const top = memberChips(role, badges)[0];
    return top ? chipNode(top) : null;
  }
  const when = (iso) => new Date(iso).toLocaleString(FR ? "fr-CA" : "en-CA", { dateStyle: "medium", timeStyle: "short" });
  const day = (iso) => new Date(iso).toLocaleDateString(FR ? "fr-CA" : "en-CA", { dateStyle: "long" });
  // Authorization rank uses account role only — badges never grant permissions.
  const RANK = { member: 0, moderator: 1, staff: 2, admin: 3 };

  // el("div", {class: "x", on: {click: f}}, "text", child)
  function el(tag, attrs, ...kids) {
    const n = document.createElement(tag);
    for (const [k, v] of Object.entries(attrs || {})) {
      if (v === null || v === undefined || v === false) continue;
      if (k === "on") for (const [e, f] of Object.entries(v)) n.addEventListener(e, f);
      else if (k === "class") n.className = v;
      else n.setAttribute(k, v === true ? "" : String(v));
    }
    for (const kid of kids.flat()) {
      if (kid === null || kid === undefined || kid === false) continue;
      n.append(typeof kid === "string" ? document.createTextNode(kid) : kid);
    }
    return n;
  }
  const root = document.getElementById("app");
  const show = (...nodes) => root.replaceChildren(...nodes);

  const S = { me: null, channels: [], current: null, msgs: new Map(), more: new Map(), unread: new Set(), friends: { friends: [], incoming: [], outgoing: [] }, ws: null, live: false };

  async function api(method, path, body) {
    const headers = {};
    if (body !== undefined) headers["Content-Type"] = "application/json";
    if (S.me && method !== "GET") headers["X-Raye-CSRF"] = S.me.csrf;
    const r = await fetch(path, { method, headers, credentials: "same-origin", body: body === undefined ? undefined : JSON.stringify(body) });
    let data = null;
    try { data = await r.json(); } catch (e) { data = null; }
    if (!r.ok) {
      const err = new Error((data && data.error) || "http_" + r.status);
      err.data = data || {};
      err.status = r.status;
      throw err;
    }
    return data;
  }

  function errorText(e) {
    if (e.message === "too_fast") return t("tooFast");
    if (e.message === "forbidden") return t("forbidden");
    if (e.message === "muted") return t("muted", { d: when(e.data.until) });
    return t("error");
  }

  // ------------------------------------------------------------------ cards

  function card(title, text, actions) {
    return el("div", { class: "center" }, el("main", { class: "card" },
      el("img", { src: "/static/logo.png", alt: "" }),
      el("h1", {}, title), ...[].concat(text).map((p) => el("p", {}, p)),
      el("div", { class: "actions" }, actions || [])));
  }

  function signedOut() {
    const go = el("button", {
      on: {
        click: () => {
          sessionStorage.removeItem("raye_community_signed_out");
          location.href = "/auth/start";
        },
      },
    }, t("signin"));
    show(card(t("title"), t("welcome"), [go]));
  }

  function requestDesktopTicket(state) {
    return new Promise((resolve) => {
      let done = false;
      const finish = (ticket) => {
        if (done) return;
        done = true;
        clearTimeout(timer);
        delete window.__rayeDesktopTicket;
        resolve(typeof ticket === "string" && ticket ? ticket : null);
      };
      const timer = setTimeout(() => finish(null), 5000);
      window.__rayeDesktopTicket = finish;
      location.href = "raye-community-auth://ticket?state=" + encodeURIComponent(state);
    });
  }

  async function tryAutoConnect() {
    if (sessionStorage.getItem("raye_community_signed_out") === "1") return false;
    if (navigator.userAgent.includes("RayeCommunityDesktop")) {
      try {
        const res = await api("POST", "/api/auth/state");
        const ticket = res && res.state ? await requestDesktopTicket(res.state) : null;
        if (ticket) {
          await api("POST", "/api/auth/ticket", { ticket });
          return true;
        }
      } catch (e) { /* fall through to silent browser SSO or button */ }
    }
    const qs = new URLSearchParams(location.search);
    if (qs.get("silent") === "1") {
      history.replaceState(null, "", "/");
      return false;
    }
    if (sessionStorage.getItem("raye_community_silent_tried") === "1") return false;
    sessionStorage.setItem("raye_community_silent_tried", "1");
    location.href = "/auth/start?silent=1";
    return "redirected";
  }

  function bannedCard(me) {
    const lines = [me.banned_until ? t("bannedUntil", { d: when(me.banned_until) }) : t("bannedForever")];
    if (me.ban_reason) lines.push(t("reason") + " : " + me.ban_reason);
    lines.push(t("appeal"));
    show(card(t("banned"), lines, [el("button", { class: "secondary", on: { click: signout } }, t("signout"))]));
  }

  async function signout() {
    sessionStorage.setItem("raye_community_signed_out", "1");
    try { await api("POST", "/api/auth/signout"); } catch (e) { /* the cookie is gone either way */ }
    if (S.ws) S.ws.close();
    S.me = null;
    signedOut();
  }

  // The account site sends people back here with the ticket in the
  // fragment, which never reaches a server log. It is removed from the
  // address at once, then posted.
  async function callback() {
    const params = new URLSearchParams(location.hash.slice(1));
    const ticket = params.get("ticket");
    const silent = params.get("silent") === "1";
    const matrix = sessionStorage.getItem("raye_matrix_signin") === "1";
    sessionStorage.removeItem("raye_matrix_signin");
    history.replaceState(null, "", "/");
    if (silent && !ticket) {
      if (matrix) {
        location.replace("/matrix-sign-in?silent=1");
        return;
      }
      return signedOut();
    }
    show(card(t("title"), t("signingIn")));
    if (!ticket) {
      if (matrix) {
        location.replace("/matrix-sign-in");
        return;
      }
      return signedOut();
    }
    try {
      await api("POST", "/api/auth/ticket", { ticket });
      sessionStorage.removeItem("raye_community_signed_out");
      sessionStorage.removeItem("raye_community_silent_tried");
      if (matrix) {
        location.replace("/matrix-sign-in?complete");
        return;
      }
      start();
    } catch (e) {
      show(card(t("title"), t("signinFailed"), [el("button", { on: { click: () => { location.href = "/auth/start"; } } }, t("retry"))]));
    }
  }

  // ------------------------------------------------------------------ chat

  async function start() {
    let me;
    try { me = await api("GET", "/api/me"); } catch (e) {
      if (e.status === 401) {
        const auto = await tryAutoConnect();
        if (auto === true) return start();
        if (auto === "redirected") return;
        return signedOut();
      }
      return show(card(t("title"), t("error"), [el("button", { on: { click: start } }, t("retry"))]));
    }
    S.me = me;
    if (me.banned) return bannedCard(me);
    try {
      S.channels = await api("GET", "/api/channels");
      S.friends = await api("GET", "/api/friends");
    } catch (e) {
      if (e.message === "banned") return start();
      return show(card(t("title"), t("error"), [el("button", { on: { click: start } }, t("retry"))]));
    }
    const wanted = new URLSearchParams(location.search).get("c");
    const first = S.channels.find((c) => c.slug === wanted) || S.channels.find((c) => c.slug === "general") || S.channels[0];
    renderShell();
    if (first) await openChannel(first.id);
    connect();
  }

  const $ = {};

  function renderShell() {
    $.chans = el("nav", { "aria-label": t("channels") });
    $.friends = el("div");
    $.status = el("span", { class: "status off" }, t("reconnecting"));
    $.title = el("h1");
    $.topic = el("span", { class: "topic" });
    $.list = el("div", { class: "messages", role: "log", "aria-live": "polite" });
    $.notice = el("p", { class: "notice", hidden: true });
    $.input = el("textarea", { rows: 1, maxlength: 2000, "aria-label": t("send") });
    $.send = el("button", { type: "submit" }, t("send"));
    $.input.addEventListener("keydown", (ev) => {
      if (ev.key === "Enter" && !ev.shiftKey) { ev.preventDefault(); $.form.requestSubmit(); }
    });
    $.input.addEventListener("input", () => { $.input.style.height = "auto"; $.input.style.height = Math.min($.input.scrollHeight, 200) + "px"; });
    $.form = el("form", { on: { submit: sendMessage } }, $.input, $.send);
    const tools = [$.status];
    if (RANK[S.me.role] >= 1) tools.push(el("button", { class: "secondary", on: { click: modPanel } }, t("moderation")));
    show(el("div", { class: "layout" },
      el("aside", { class: "side" },
        el("div", { class: "brand" }, el("img", { src: "/static/logo.png", alt: "" }), el("strong", {}, t("title")), el("span", { class: "beta" }, t("beta"))),
        el("div", { class: "side-scroll" }, el("h2", {}, t("channels")), $.chans, el("h2", {}, t("friends")), $.friends),
        el("div", { class: "me" }, el("span", { class: "dot on" }), el("span", { class: "who" }, S.me.name),
          topChipNode(S.me.role, S.me.badges),
          el("button", { class: "quiet", on: { click: signout } }, t("signout")))),
      el("section", { class: "main" },
        el("header", { class: "head" }, $.title, $.topic, el("div", { class: "tools" }, tools)),
        $.list,
        el("div", { class: "composer" }, $.notice, $.form))));
    renderChannels();
    renderFriends();
  }

  function renderChannels() {
    $.chans.replaceChildren(...S.channels.map((c) => el("button", {
      class: "chan", "aria-current": c.id === S.current ? "true" : "false",
      on: { click: () => openChannel(c.id) },
    }, el("span", { "aria-hidden": "true" }, "#"), c.name, S.unread.has(c.id) ? el("span", { class: "unread", "aria-label": "new" }) : null)));
  }

  function person(p, extra) {
    return el("div", { class: "person" },
      p.online !== undefined ? el("span", { class: "dot" + (p.online ? " on" : ""), title: p.online ? t("online") : t("offline") }) : null,
      el("button", { class: "name", on: { click: () => userCard(p.id) } }, p.name), extra || null);
  }

  function renderFriends() {
    const f = S.friends;
    const parts = [];
    if (f.incoming.length) {
      parts.push(el("h2", {}, t("requests")));
      for (const p of f.incoming) {
        parts.push(el("div", { class: "request" }, el("div", {}, p.name), el("div", { class: "row" },
          el("button", { on: { click: () => act(() => api("POST", "/api/friends/requests/" + p.id + "/accept")) } }, t("accept")),
          el("button", { class: "secondary", on: { click: () => act(() => api("DELETE", "/api/friends/requests/" + p.id)) } }, t("decline")))));
      }
    }
    if (f.friends.length) parts.push(...f.friends.map((p) => person(p)));
    else parts.push(el("p", { class: "notice pad" }, t("noFriends")));
    if (f.outgoing.length) {
      parts.push(el("h2", {}, t("sent")));
      parts.push(...f.outgoing.map((p) => person(p, el("button", { class: "quiet", on: { click: () => act(() => api("DELETE", "/api/friends/requests/" + p.id)) } }, t("cancel")))));
    }
    const results = el("div");
    let timer = null;
    const q = el("input", { type: "search", placeholder: t("findPeople"), "aria-label": t("findPeople") });
    q.addEventListener("input", () => {
      clearTimeout(timer);
      timer = setTimeout(async () => {
        if (q.value.trim().length < 2) return results.replaceChildren();
        try {
          const found = await api("GET", "/api/users?q=" + encodeURIComponent(q.value.trim()));
          results.replaceChildren(...found.filter((p) => p.id !== S.me.id).map((p) => person(p)));
        } catch (e) { results.replaceChildren(); }
      }, 250);
    });
    parts.push(el("div", { class: "search" }, q), results);
    $.friends.replaceChildren(...parts);
  }

  async function refreshFriends() {
    try { S.friends = await api("GET", "/api/friends"); renderFriends(); } catch (e) { /* next event retries */ }
  }

  async function act(fn) {
    try { await fn(); } catch (e) { flash(errorText(e), true); }
    await refreshFriends();
  }

  function flash(text, bad) {
    $.notice.textContent = text;
    $.notice.className = "notice" + (bad ? " error" : "");
    $.notice.hidden = false;
    clearTimeout(flash.timer);
    flash.timer = setTimeout(() => updateComposer(), 4000);
  }

  function updateComposer() {
    const c = S.channels.find((x) => x.id === S.current);
    const muted = S.me.muted_until && new Date(S.me.muted_until) > new Date();
    const readOnly = c && c.read_only && RANK[S.me.role] < 1;
    $.input.disabled = $.send.disabled = !c || muted || readOnly;
    $.input.placeholder = c ? t("write", { c: c.name }) : "";
    if (muted) { $.notice.textContent = t("muted", { d: when(S.me.muted_until) }); $.notice.className = "notice error"; $.notice.hidden = false; }
    else if (readOnly) { $.notice.textContent = t("readOnly"); $.notice.className = "notice"; $.notice.hidden = false; }
    else $.notice.hidden = true;
  }

  async function openChannel(id) {
    S.current = id;
    S.unread.delete(id);
    const c = S.channels.find((x) => x.id === id);
    $.title.textContent = "# " + c.name;
    $.topic.textContent = c.topic;
    document.title = "#" + c.name + " - " + t("title");
    history.replaceState(null, "", "/?c=" + encodeURIComponent(c.slug));
    renderChannels();
    updateComposer();
    if (!S.msgs.has(id)) await loadPage(id);
    renderMessages(true);
  }

  async function loadPage(id, before) {
    const q = before ? "?before=" + before : "";
    const page = await api("GET", "/api/channels/" + id + "/messages" + q);
    const have = S.msgs.get(id) || [];
    S.msgs.set(id, page.messages.concat(have));
    S.more.set(id, page.more);
  }

  function canDelete(m) {
    return m.author.id === S.me.id || (RANK[S.me.role] >= 1 && RANK[m.author.role] < RANK[S.me.role]);
  }

  function messageNode(m) {
    const actions = [];
    if (m.author.id !== S.me.id) actions.push(el("button", { class: "quiet", on: { click: () => reportDialog(m) } }, t("report")));
    if (canDelete(m)) actions.push(el("button", { class: "quiet", on: { click: () => api("DELETE", "/api/messages/" + m.id).catch((e) => flash(errorText(e), true)) } }, t("delete")));
    return el("article", { class: "msg", "data-id": m.id },
      el("div", { class: "meta" },
        el("button", { class: "author", on: { click: () => userCard(m.author.id) } }, m.author.name),
        topChipNode(m.author.role, m.author.badges),
        el("time", { datetime: m.created_at }, when(m.created_at))),
      el("p", { class: "body" }, m.body),
      actions.length ? el("div", { class: "actions" }, actions) : null);
  }

  function renderMessages(toBottom) {
    const id = S.current;
    const msgs = S.msgs.get(id) || [];
    const kids = [];
    if (S.more.get(id)) {
      kids.push(el("button", { class: "secondary older", on: { click: async () => {
        const h = $.list.scrollHeight;
        await loadPage(id, msgs[0].id);
        renderMessages(false);
        $.list.scrollTop = $.list.scrollHeight - h;
      } } }, t("older")));
    }
    if (!msgs.length) kids.push(el("p", { class: "empty" }, t("empty")));
    kids.push(...msgs.map(messageNode));
    $.list.replaceChildren(...kids);
    if (toBottom) $.list.scrollTop = $.list.scrollHeight;
  }

  async function sendMessage(ev) {
    ev.preventDefault();
    const body = $.input.value;
    if (!body.trim()) return;
    $.send.disabled = true;
    try {
      await api("POST", "/api/channels/" + S.current + "/messages", { body });
      $.input.value = "";
      $.input.style.height = "auto";
    } catch (e) {
      flash(errorText(e), true);
    } finally {
      updateComposer();
      $.input.focus();
    }
  }

  // ------------------------------------------------------------------ live feed

  let backoff = 1000;
  function connect() {
    const ws = new WebSocket((location.protocol === "https:" ? "wss://" : "ws://") + location.host + "/api/ws");
    S.ws = ws;
    ws.addEventListener("open", () => { backoff = 1000; setLive(true); });
    ws.addEventListener("message", (ev) => { try { onEvent(JSON.parse(ev.data)); } catch (e) { /* ignore a bad frame */ } });
    ws.addEventListener("close", () => {
      setLive(false);
      if (S.ws !== ws || !S.me || S.me.banned) return;
      setTimeout(async () => {
        // A closed feed may mean a ban or a lost session: ask first.
        try { const me = await api("GET", "/api/me"); if (me.banned) { S.me = me; return bannedCard(me); } } catch (e) {
          if (e.status === 401) return signedOut();
        }
        connect();
      }, backoff);
      backoff = Math.min(backoff * 2, 30000);
    });
  }

  function setLive(on) {
    if (!$.status) return;
    $.status.textContent = on ? t("connected") : t("reconnecting");
    $.status.className = "status" + (on ? "" : " off");
  }

  function onEvent(e) {
    switch (e.type) {
      case "message": {
        const m = e.message;
        const list = S.msgs.get(m.channel_id);
        if (list && !list.some((x) => x.id === m.id)) list.push(m);
        if (m.channel_id === S.current) {
          const atBottom = $.list.scrollHeight - $.list.scrollTop - $.list.clientHeight < 80;
          renderMessages(atBottom || m.author.id === S.me.id);
        } else { S.unread.add(m.channel_id); renderChannels(); }
        break;
      }
      case "message_deleted": {
        const list = S.msgs.get(e.channel_id);
        if (list) S.msgs.set(e.channel_id, list.filter((x) => x.id !== e.id));
        if (e.channel_id === S.current) renderMessages(false);
        break;
      }
      case "channel":
        if (!S.channels.some((c) => c.id === e.channel.id)) { S.channels.push(e.channel); renderChannels(); }
        break;
      case "presence":
        for (const f of S.friends.friends) if (f.id === e.id) f.online = e.online;
        renderFriends();
        break;
      case "friends": case "friend_request":
        refreshFriends();
        break;
      case "muted": S.me.muted_until = e.until; updateComposer(); break;
      case "unmuted": S.me.muted_until = null; updateComposer(); break;
      case "role": start(); break;
      case "banned": S.me.banned = true; S.me.banned_until = e.until; S.me.ban_reason = e.reason; bannedCard(S.me); break;
      case "signed_out": S.me = null; signedOut(); break;
      case "resync": S.msgs.clear(); if (S.current) openChannel(S.current); break;
      default: break;
    }
  }

  // ------------------------------------------------------------------ dialogs

  function dialog(...kids) {
    const d = el("dialog", {}, ...kids, el("div", { class: "close" }, el("button", { class: "secondary", on: { click: () => d.close() } }, t("close"))));
    d.addEventListener("close", () => d.remove());
    document.body.append(d);
    d.showModal();
    return d;
  }

  function reportDialog(m) {
    const why = el("textarea", { rows: 3, maxlength: 500, id: "why" });
    const out = el("p", { class: "sub" });
    const go = el("button", { on: { click: async () => {
      go.disabled = true;
      try { await api("POST", "/api/messages/" + m.id + "/report", { reason: why.value }); out.textContent = t("reported"); }
      catch (e) { out.textContent = e.message === "already_reported" ? t("already") : errorText(e); go.disabled = false; }
    } } }, t("report"));
    dialog(el("h2", {}, t("reportTitle")), el("p", { class: "item quote" }, m.body), el("label", { for: "why" }, t("reportWhy")), why, el("div", { class: "row" }, go), out);
  }

  async function userCard(id) {
    let u;
    try { u = await api("GET", "/api/users/" + id); } catch (e) { return flash(errorText(e), true); }
    const out = el("p", { class: "sub" });
    const chips = memberChips(u.role, u.badges);
    const subParts = [];
    if (!chips.length) subParts.push(roleName(u.role));
    subParts.push(t("memberSince", { d: day(u.member_since) }));
    if (u.online !== undefined) subParts.push(u.online ? t("online") : t("offline"));
    const kids = [el("h2", {}, u.name),
      chips.length ? el("p", { class: "badges" }, ...chips.map(chipNode)) : null,
      el("p", { class: "sub" }, subParts.join(" · "))];
    const fr = el("div", { class: "row" });
    const friendAct = async (fn) => { try { await fn(); out.textContent = t("done"); } catch (e) { out.textContent = errorText(e); } refreshFriends(); };
    if (u.friend === "none") fr.append(el("button", { on: { click: () => friendAct(() => api("POST", "/api/friends/requests", { to: u.id })) } }, t("addFriend")));
    if (u.friend === "outgoing") fr.append(el("button", { disabled: true }, t("requested")));
    if (u.friend === "incoming") fr.append(el("button", { on: { click: () => friendAct(() => api("POST", "/api/friends/requests/" + u.id + "/accept")) } }, t("accept")));
    if (u.friend === "friends") fr.append(el("button", { class: "secondary", on: { click: () => friendAct(() => api("DELETE", "/api/friends/" + u.id)) } }, t("removeFriend")));
    kids.push(fr);
    if (u.friend !== "self" && RANK[S.me.role] >= 1 && RANK[u.role] < RANK[S.me.role]) {
      const reason = el("input", { id: "modreason", maxlength: 500 });
      const mod = (path, body) => async () => {
        try { await api("POST", "/api/mod/users/" + u.id + "/" + path, body ? Object.assign({ reason: reason.value }, body) : undefined); out.textContent = t("done"); }
        catch (e) { out.textContent = errorText(e); }
      };
      const row = (label, buttons) => el("div", { class: "row" }, el("strong", { class: "full" }, label), buttons);
      kids.push(el("label", { for: "modreason" }, t("reasonShown")), reason,
        row(t("mute"), [["10 min", 10], ["1 h", 60], ["24 h", 1440]].map(([l, m]) => el("button", { class: "secondary", on: { click: mod("mute", { minutes: m }) } }, l)).concat([el("button", { class: "quiet", on: { click: mod("unmute") } }, t("unmute"))])),
        row(t("ban"), [["1 d", 1440], ["7 d", 10080]].map(([l, m]) => el("button", { class: "danger", on: { click: mod("ban", { minutes: m }) } }, l))
          .concat(S.me.role === "staff" ? [el("button", { class: "danger", on: { click: mod("ban", {}) } }, t("forever"))] : [])
          .concat([el("button", { class: "quiet", on: { click: mod("unban") } }, t("unban"))])));
      // Roles are given on the Raye account site, not here.
    }
    kids.push(out);
    dialog(...kids);
  }

  function modPanel() {
    const body = el("div", { class: "list" });
    const tabR = el("button", { class: "secondary", role: "tab", "aria-selected": "true" }, t("reports"));
    const tabL = el("button", { class: "secondary", role: "tab", "aria-selected": "false" }, t("log"));
    async function reports() {
      tabR.setAttribute("aria-selected", "true"); tabL.setAttribute("aria-selected", "false");
      let list;
      try { list = await api("GET", "/api/mod/reports?status=open"); } catch (e) { return body.replaceChildren(el("p", {}, errorText(e))); }
      if (!list.length) return body.replaceChildren(el("p", { class: "sub" }, t("noReports")));
      body.replaceChildren(...list.map((r) => el("div", { class: "item" },
        el("div", {}, el("button", { class: "quiet", on: { click: () => userCard(r.author.id) } }, r.author.name), " ", el("span", { class: "small" }, t("reportedBy", { n: r.reporter.name }) + " · " + when(r.created_at))),
        el("p", { class: "quote" }, r.message.deleted ? "—" : r.message.body),
        r.reason ? el("p", { class: "small" }, t("reason") + " : " + r.reason) : null,
        el("div", { class: "row" },
          !r.message.deleted ? el("button", { class: "danger", on: { click: async () => { await api("DELETE", "/api/messages/" + r.message.id).catch(() => {}); await api("POST", "/api/mod/reports/" + r.id, { status: "resolved" }).catch(() => {}); reports(); } } }, t("delete")) : null,
          el("button", { class: "secondary", on: { click: async () => { await api("POST", "/api/mod/reports/" + r.id, { status: "resolved" }).catch(() => {}); reports(); } } }, t("resolve")),
          el("button", { class: "quiet", on: { click: async () => { await api("POST", "/api/mod/reports/" + r.id, { status: "dismissed" }).catch(() => {}); reports(); } } }, t("dismiss"))))));
    }
    async function log() {
      tabL.setAttribute("aria-selected", "true"); tabR.setAttribute("aria-selected", "false");
      let list;
      try { list = await api("GET", "/api/mod/log"); } catch (e) { return body.replaceChildren(el("p", {}, errorText(e))); }
      body.replaceChildren(...list.map((l) => el("div", { class: "item" },
        el("div", {}, el("strong", {}, l.action), " ", l.target ? (l.target.name || l.target.id) : "", " ", el("span", { class: "small" }, t("by", { n: l.actor.name || l.actor.id }) + " · " + when(l.created_at))),
        l.reason ? el("p", { class: "small" }, t("reason") + " : " + l.reason) : null,
        l.details && l.details.body ? el("p", { class: "quote" }, l.details.body) : null)));
    }
    tabR.addEventListener("click", reports);
    tabL.addEventListener("click", log);
    dialog(el("h2", {}, t("moderation")), el("div", { class: "tabs", role: "tablist" }, tabR, tabL), body);
    reports();
  }

  if (location.pathname === "/auth/callback") callback();
  else start();
})();
