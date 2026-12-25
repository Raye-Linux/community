"use strict";

// Discord-style Server Settings modal for Raye Team & Admins (Roles, Members, Categories, Channels & Permissions).
(function initRayeServerSettings() {
  let csrfToken = null;
  let state = null;
  let activeTab = "roles";
  let selectedRoleId = null;
  let selectedChannelId = null;
  let memberFilter = "";
  let modalEl = null;
  let busy = false;
  let toastTimer = null;

  const isFr = (navigator.language || "").toLowerCase().startsWith("fr");
  const T = (en, fr) => (isFr ? fr : en);

  const PERM_LIST = [
    ["administrator", T("Administrator (All Channels & Permissions)", "Administrateur (Tous les salons et permissions)")],
    ["manage_channels", T("Manage Channels", "Gérer les salons")],
    ["manage_roles", T("Manage Roles", "Gérer les rôles")],
    ["kick_ban", T("Kick & Ban Members", "Expulser et bannir")],
    ["manage_messages", T("Delete / Pin Messages", "Supprimer / épingler des messages")],
    ["mention_everyone", T("Mention @everyone & @here", "Mentionner @everyone et @here")],
    ["send_messages", T("Send Messages", "Envoyer des messages")],
  ];

  async function api(method, path, body) {
    const headers = {};
    if (body !== undefined) headers["Content-Type"] = "application/json";
    if (method !== "GET" && csrfToken) headers["x-raye-csrf"] = csrfToken;
    const res = await fetch(path, {
      method,
      headers,
      body: body !== undefined ? JSON.stringify(body) : undefined,
      cache: "no-store",
    });
    if (!res.ok) {
      let msg = `HTTP ${res.status}`;
      try {
        const j = await res.json();
        if (j && j.error) msg = j.error;
      } catch { /* ignore */ }
      throw new Error(msg);
    }
    return res.json();
  }

  function showToast(text, isErr) {
    let el = document.getElementById("rss-toast");
    if (!el) {
      el = document.createElement("div");
      el.id = "rss-toast";
      document.body.appendChild(el);
    }
    el.textContent = text;
    el.style.background = isErr ? "#c0392b" : "var(--raye-accent, #7b3cff)";
    el.style.color = isErr ? "" : "var(--raye-accent-on, #fff)";
    el.style.opacity = "1";
    clearTimeout(toastTimer);
    toastTimer = setTimeout(() => { el.style.opacity = "0"; }, 2600);
  }

  function injectStyles() {
    if (document.getElementById("rss-styles")) return;
    const s = document.createElement("style");
    s.id = "rss-styles";
    s.textContent = `
      #rss-trigger {
        position: fixed; bottom: 14px; left: 14px; z-index: 950;
        display: inline-flex; align-items: center; gap: 7px;
        background: #232030; color: #f2f1f5; border: 1px solid rgba(141,85,255,0.5);
        border-radius: 10px; padding: 7px 12px; font-size: 12.5px; font-weight: 600;
        cursor: pointer; box-shadow: 0 6px 20px rgba(0,0,0,0.45);
        font-family: Inter, -apple-system, BlinkMacSystemFont, 'Segoe UI', sans-serif;
        transition: background 140ms ease, transform 120ms ease;
      }
      #rss-trigger:hover { background: #312b45; transform: translateY(-1px); }
      #rss-overlay {
        position: fixed; inset: 0; z-index: 2147483000;
        background: rgba(8, 8, 12, 0.78); backdrop-filter: blur(6px);
        display: flex; align-items: center; justify-content: center; padding: 16px;
        font-family: Inter, -apple-system, BlinkMacSystemFont, 'Segoe UI', sans-serif;
        color: #f2f1f5;
      }
      #rss-modal {
        width: min(1040px, 96vw); height: min(720px, 90vh);
        background: #14131a; border: 1px solid rgba(255,255,255,0.1);
        border-radius: 14px; display: flex; flex-direction: column; overflow: hidden;
        box-shadow: 0 24px 70px rgba(0,0,0,0.7);
      }
      .rss-topbar {
        display: flex; align-items: center; justify-content: space-between;
        padding: 14px 18px; background: #1a1824; border-bottom: 1px solid rgba(255,255,255,0.08);
      }
      .rss-tabs { display: flex; gap: 8px; }
      .rss-tab {
        background: transparent; color: #b5b1c7; border: none; border-radius: 8px;
        padding: 7px 14px; font-size: 13px; font-weight: 600; cursor: pointer;
      }
      .rss-tab.active { background: #7b3cff; color: var(--raye-accent-on, #fff); }
      .rss-close {
        background: #272434; color: #d8d5e5; border: none; border-radius: 8px;
        width: 32px; height: 32px; font-size: 18px; cursor: pointer;
      }
      .rss-body { flex: 1; display: flex; min-height: 0; }
      .rss-left {
        width: 260px; flex-shrink: 0; background: #181621;
        border-right: 1px solid rgba(255,255,255,0.08);
        display: flex; flex-direction: column; padding: 12px; gap: 8px; overflow-y: auto;
      }
      .rss-right {
        flex: 1; padding: 18px 22px; overflow-y: auto; display: flex; flex-direction: column; gap: 16px;
      }
      .rss-list-item {
        display: flex; align-items: center; gap: 8px; width: 100%; text-align: left;
        background: transparent; color: #d6d3e6; border: none; border-radius: 8px;
        padding: 8px 10px; font-size: 13px; cursor: pointer;
      }
      .rss-list-item:hover { background: rgba(255,255,255,0.05); }
      .rss-list-item.active { background: rgba(123,60,255,0.22); color: #fff; font-weight: 600; }
      .rss-dot { width: 10px; height: 10px; border-radius: 50%; flex-shrink: 0; }
      .rss-cat-hdr {
        font-size: 11px; font-weight: 700; text-transform: uppercase; letter-spacing: 0.06em;
        color: #8f8aa6; padding: 10px 6px 2px; display: flex; justify-content: space-between;
      }
      .rss-btn {
        background: #7b3cff; color: var(--raye-accent-on, #fff); border: none; border-radius: 8px;
        padding: 8px 14px; font-size: 13px; font-weight: 600; cursor: pointer;
      }
      .rss-btn.sec { background: #292638; color: #e2e0ee; }
      .rss-btn.danger { background: #c0392b; color: #fff; }
      .rss-btn:disabled { opacity: 0.5; cursor: not-allowed; }
      .rss-field { display: flex; flex-direction: column; gap: 6px; }
      .rss-field label { font-size: 12px; font-weight: 600; color: #a7a3bc; text-transform: uppercase; }
      .rss-input, .rss-select {
        background: #0f0e14; color: #f2f1f5; border: 1px solid rgba(255,255,255,0.12);
        border-radius: 8px; padding: 8px 10px; font-size: 13.5px;
      }
      .rss-row { display: flex; gap: 12px; flex-wrap: wrap; align-items: center; }
      .rss-card {
        background: #1b1926; border: 1px solid rgba(255,255,255,0.07);
        border-radius: 10px; padding: 14px; display: flex; flex-direction: column; gap: 10px;
      }
      .rss-check {
        display: flex; align-items: center; justify-content: space-between;
        padding: 6px 8px; border-radius: 7px; font-size: 13px; cursor: pointer;
      }
      .rss-check:hover { background: rgba(255,255,255,0.04); }
      .rss-check input { width: 16px; height: 16px; accent-color: #7b3cff; cursor: pointer; }
      #rss-toast {
        position: fixed; bottom: 20px; right: 20px; z-index: 2147483647;
        color: #fff; padding: 10px 16px; border-radius: 10px; font-size: 13px; font-weight: 600;
        box-shadow: 0 10px 28px rgba(0,0,0,0.5); opacity: 0; transition: opacity 180ms ease;
        pointer-events: none; font-family: Inter, sans-serif;
      }
      @media (max-width: 720px) {
        .rss-body { flex-direction: column; }
        .rss-left { width: 100%; max-height: 190px; border-right: none; border-bottom: 1px solid rgba(255,255,255,0.08); }
      }
    `;
    document.head.appendChild(s);
  }

  async function refreshState() {
    state = await api("GET", "/api/server/state");
    if (!selectedRoleId && state.roles.length) selectedRoleId = state.roles[0].id;
    if (!selectedChannelId && state.channels.length) {
      const firstRoom = state.channels.find((c) => !c.is_space) || state.channels[0];
      selectedChannelId = firstRoom.room_id;
    }
    renderModal();
  }

  function renderRolesTab(left, right) {
    const newBtn = document.createElement("button");
    newBtn.className = "rss-btn";
    newBtn.textContent = "+ " + T("Create Role", "Créer un rôle");
    newBtn.onclick = async () => {
      const name = prompt(T("New role name:", "Nom du nouveau rôle :"));
      if (!name || !name.trim()) return;
      const plStr = prompt(T("Power level (1 to 89, e.g. 45):", "Niveau de pouvoir (1 à 89, ex: 45) :"), "45");
      const pl = parseInt(plStr || "45", 10);
      if (isNaN(pl) || pl < 1 || pl >= 100) return showToast(T("Invalid power level", "Niveau invalide"), true);
      try {
        const created = await api("POST", "/api/server/roles", {
          name: name.trim(),
          color: "#8d55ff",
          power_level: pl,
          permissions: { send_messages: true },
        });
        selectedRoleId = created.id;
        showToast(T("Role created & synced to all channels", "Rôle créé et synchronisé dans tous les salons"));
        await refreshState();
      } catch (e) {
        showToast(e.message, true);
      }
    };
    left.appendChild(newBtn);

    for (const r of state.roles) {
      const item = document.createElement("button");
      item.className = "rss-list-item" + (r.id === selectedRoleId ? " active" : "");
      item.innerHTML = `<span class="rss-dot" style="background:${r.color || "#99aab5"}"></span>
        <span style="flex:1;overflow:hidden;text-overflow:ellipsis;white-space:nowrap">${r.name}</span>
        <span style="font-size:11px;color:#8e89a6">${r.power_level}</span>`;
      item.onclick = () => { selectedRoleId = r.id; renderModal(); };
      left.appendChild(item);
    }

    const role = state.roles.find((r) => r.id === selectedRoleId);
    if (!role) return;

    // Display & Permissions card
    const card = document.createElement("div");
    card.className = "rss-card";
    card.innerHTML = `<div style="font-weight:700;font-size:15px">${T("Role Settings", "Paramètres du rôle")} — ${role.name}</div>`;

    const row = document.createElement("div");
    row.className = "rss-row";
    row.innerHTML = `
      <div class="rss-field" style="flex:1;min-width:180px">
        <label>${T("Role Name", "Nom du rôle")}</label>
        <input id="rss-r-name" class="rss-input" value="${role.name.replace(/"/g, "&quot;")}" />
      </div>
      <div class="rss-field" style="width:90px">
        <label>${T("Color", "Couleur")}</label>
        <input id="rss-r-color" type="color" class="rss-input" style="height:38px;padding:3px" value="${role.color || "#8d55ff"}" />
      </div>
      <div class="rss-field" style="width:110px">
        <label>${T("Power Level", "Niveau")}</label>
        <input id="rss-r-pl" type="number" min="-1" max="99" class="rss-input" value="${role.power_level}" ${role.is_system ? "disabled" : ""} />
      </div>
    `;
    card.appendChild(row);

    const permsBox = document.createElement("div");
    permsBox.innerHTML = `<div style="font-size:12px;font-weight:700;color:#a7a3bc;text-transform:uppercase;margin:6px 0 4px">${T("Permissions", "Permissions")}</div>`;
    for (const [key, label] of PERM_LIST) {
      const checked = !!(role.permissions && role.permissions[key]);
      const lbl = document.createElement("label");
      lbl.className = "rss-check";
      lbl.innerHTML = `<span>${label}</span><input type="checkbox" data-perm="${key}" ${checked ? "checked" : ""} />`;
      permsBox.appendChild(lbl);
    }
    card.appendChild(permsBox);

    const btns = document.createElement("div");
    btns.className = "rss-row";
    const saveBtn = document.createElement("button");
    saveBtn.className = "rss-btn";
    saveBtn.textContent = T("Save Role (All Channels)", "Enregistrer (Tous les salons)");
    saveBtn.onclick = async () => {
      const perms = {};
      permsBox.querySelectorAll("input[data-perm]").forEach((cb) => { perms[cb.dataset.perm] = cb.checked; });
      try {
        await api("PUT", `/api/server/roles/${encodeURIComponent(role.id)}`, {
          name: document.getElementById("rss-r-name").value.trim(),
          color: document.getElementById("rss-r-color").value,
          power_level: parseInt(document.getElementById("rss-r-pl").value, 10),
          permissions: perms,
        });
        showToast(T("Role updated across all channels", "Rôle mis à jour dans tous les salons"));
        await refreshState();
      } catch (e) {
        showToast(e.message, true);
      }
    };
    btns.appendChild(saveBtn);

    if (!role.is_system) {
      const delBtn = document.createElement("button");
      delBtn.className = "rss-btn danger";
      delBtn.textContent = T("Delete Role", "Supprimer");
      delBtn.onclick = async () => {
        if (!confirm(T(`Delete role "${role.name}"?`, `Supprimer le rôle « ${role.name} » ?`))) return;
        try {
          await api("DELETE", `/api/server/roles/${encodeURIComponent(role.id)}`);
          selectedRoleId = null;
          showToast(T("Role deleted", "Rôle supprimé"));
          await refreshState();
        } catch (e) {
          showToast(e.message, true);
        }
      };
      btns.appendChild(delBtn);
    }
    card.appendChild(btns);
    right.appendChild(card);

    // Members assignment card (except Members default role)
    if (role.id !== "members" && role.id !== "bot") {
      const mCard = document.createElement("div");
      mCard.className = "rss-card";
      mCard.innerHTML = `<div style="font-weight:700;font-size:14px">${T("Members with this role", "Membres ayant ce rôle")} (${role.name})</div>`;
      const search = document.createElement("input");
      search.className = "rss-input";
      search.placeholder = T("Search member...", "Rechercher un membre...");
      search.value = memberFilter;
      search.oninput = () => { memberFilter = search.value; renderModal(); };
      mCard.appendChild(search);

      const list = document.createElement("div");
      list.style.maxHeight = "240px";
      list.style.overflowY = "auto";
      const q = memberFilter.trim().toLowerCase();
      for (const m of state.members) {
        if (q && !m.name.toLowerCase().includes(q) && !(m.localpart || "").toLowerCase().includes(q)) continue;
        const has = m.role_ids.includes(role.id);
        const lbl = document.createElement("label");
        lbl.className = "rss-check";
        lbl.innerHTML = `<span><strong>${m.name}</strong> <span style="color:#8f8aa6;font-size:12px">${m.mxid || ""} (PL ${m.effective_pl})</span></span>`;
        const cb = document.createElement("input");
        cb.type = "checkbox";
        cb.checked = has;
        cb.disabled = busy;
        cb.onchange = async () => {
          busy = true;
          const next = cb.checked
            ? Array.from(new Set([...m.role_ids, role.id]))
            : m.role_ids.filter((id) => id !== role.id);
          try {
            await api("PUT", `/api/server/members/${encodeURIComponent(m.account_id)}/roles`, { role_ids: next });
            showToast(T(`Updated ${m.name} across all channels`, `${m.name} mis à jour dans tous les salons`));
            await refreshState();
          } catch (e) {
            showToast(e.message, true);
            cb.checked = !cb.checked;
          } finally {
            busy = false;
          }
        };
        lbl.appendChild(cb);
        list.appendChild(lbl);
      }
      mCard.appendChild(list);
      right.appendChild(mCard);
    }
  }

  function renderChannelsTab(left, right) {
    const actions = document.createElement("div");
    actions.style.display = "flex";
    actions.style.gap = "6px";

    const newChBtn = document.createElement("button");
    newChBtn.className = "rss-btn";
    newChBtn.style.flex = "1";
    newChBtn.textContent = "+ " + T("Channel", "Salon");
    newChBtn.onclick = async () => {
      const name = prompt(T("Channel name (e.g. announcements-fr):", "Nom du salon (ex: annonces-fr) :"));
      if (!name || !name.trim()) return;
      const isPriv = confirm(T("Make this a PRIVATE channel? (OK = Private, Cancel = Public)", "Rendre ce salon PRIVÉ ? (OK = Privé, Annuler = Public)"));
      const cur = state.channels.find((c) => c.room_id === selectedChannelId);
      const catId = cur ? (cur.is_space ? cur.room_id : cur.category_id) : null;
      try {
        const res = await api("POST", "/api/server/channels", {
          name: name.trim(),
          topic: "",
          category_id: catId,
          private: isPriv,
          events_default: 0,
          view_role_ids: isPriv ? ["raye-team", "admin"] : [],
        });
        selectedChannelId = res.room_id;
        showToast(T("Channel created!", "Salon créé !"));
        await refreshState();
      } catch (e) {
        showToast(e.message, true);
      }
    };

    const newCatBtn = document.createElement("button");
    newCatBtn.className = "rss-btn sec";
    newCatBtn.textContent = "+ " + T("Category", "Catégorie");
    newCatBtn.onclick = async () => {
      const name = prompt(T("Category name:", "Nom de la catégorie :"));
      if (!name || !name.trim()) return;
      const isPriv = confirm(T("Private category? (OK = Private, Cancel = Public)", "Catégorie privée ? (OK = Privée, Annuler = Publique)"));
      try {
        const res = await api("POST", "/api/server/categories", { name: name.trim(), private: isPriv });
        selectedChannelId = res.room_id;
        showToast(T("Category created!", "Catégorie créée !"));
        await refreshState();
      } catch (e) {
        showToast(e.message, true);
      }
    };
    actions.appendChild(newChBtn);
    actions.appendChild(newCatBtn);
    left.appendChild(actions);

    const spaces = state.channels.filter((c) => c.is_space);
    const rooms = state.channels.filter((c) => !c.is_space);
    for (const sp of spaces) {
      const hdr = document.createElement("div");
      hdr.className = "rss-cat-hdr";
      hdr.innerHTML = `<span>${sp.is_private ? "🔒 " : ""}${sp.name}</span>`;
      hdr.style.cursor = "pointer";
      hdr.onclick = () => { selectedChannelId = sp.room_id; renderModal(); };
      left.appendChild(hdr);
      for (const ch of rooms.filter((r) => r.category_id === sp.room_id)) {
        const item = document.createElement("button");
        item.className = "rss-list-item" + (ch.room_id === selectedChannelId ? " active" : "");
        item.textContent = (ch.is_private ? "🔒 " : "# ") + ch.name;
        item.onclick = () => { selectedChannelId = ch.room_id; renderModal(); };
        left.appendChild(item);
      }
    }
    const ungrouped = rooms.filter((r) => !spaces.some((s) => s.room_id === r.category_id));
    if (ungrouped.length) {
      const hdr = document.createElement("div");
      hdr.className = "rss-cat-hdr";
      hdr.textContent = T("Other Channels", "Autres salons");
      left.appendChild(hdr);
      for (const ch of ungrouped) {
        const item = document.createElement("button");
        item.className = "rss-list-item" + (ch.room_id === selectedChannelId ? " active" : "");
        item.textContent = (ch.is_private ? "🔒 " : "# ") + ch.name;
        item.onclick = () => { selectedChannelId = ch.room_id; renderModal(); };
        left.appendChild(item);
      }
    }

    const ch = state.channels.find((c) => c.room_id === selectedChannelId);
    if (!ch) return;

    const card = document.createElement("div");
    card.className = "rss-card";
    card.innerHTML = `<div style="font-weight:700;font-size:15px">${ch.is_space ? "📁 " : "# "}${ch.name}</div>`;

    const form = document.createElement("div");
    form.style.display = "flex";
    form.style.flexDirection = "column";
    form.style.gap = "12px";

    const sendOpts = state.roles
      .filter((r) => r.power_level >= 0)
      .map((r) => `<option value="${r.power_level}" ${ch.events_default === r.power_level ? "selected" : ""}>${r.name} (PL ${r.power_level}+)</option>`)
      .join("");

    form.innerHTML = `
      <div class="rss-field">
        <label>${T("Channel Name", "Nom du salon")}</label>
        <input id="rss-c-name" class="rss-input" value="${ch.name.replace(/"/g, "&quot;")}" />
      </div>
      <div class="rss-field">
        <label>${T("Topic / Description", "Description")}</label>
        <input id="rss-c-topic" class="rss-input" value="${(ch.topic || "").replace(/"/g, "&quot;")}" />
      </div>
      <div class="rss-row">
        <label class="rss-check" style="flex:1;background:#14131c">
          <span>🔒 ${T("Private Channel (only selected roles + Admins can view)", "Salon privé (seuls les rôles choisis + Admins peuvent voir)")}</span>
          <input id="rss-c-priv" type="checkbox" ${ch.is_private ? "checked" : ""} />
        </label>
      </div>
      <div class="rss-field">
        <label>${T("Who can send messages (Read-only = Bot/Admin/Raye Team)", "Qui peut envoyer des messages")}</label>
        <select id="rss-c-send" class="rss-select">${sendOpts}</select>
      </div>
    `;
    card.appendChild(form);

    // Per-role view overrides
    const ovBox = document.createElement("div");
    ovBox.innerHTML = `<div style="font-size:12px;font-weight:700;color:#a7a3bc;text-transform:uppercase;margin:6px 0 4px">${T("Roles allowed to view when Private", "Rôles autorisés à voir (si salon privé)")}</div>`;
    const ovByRole = {};
    for (const o of ch.overrides || []) ovByRole[o.role_id] = o;
    for (const r of state.roles) {
      if (r.id === "members" || r.id === "muted" || r.id === "bot") continue;
      const always = r.power_level >= 70;
      const allowed = always || (ovByRole[r.id] && ovByRole[r.id].allow_view === true);
      const lbl = document.createElement("label");
      lbl.className = "rss-check";
      lbl.innerHTML = `<span><span class="rss-dot" style="display:inline-block;margin-right:8px;background:${r.color}"></span>${r.name}${always ? " (" + T("Always", "Toujours") + ")" : ""}</span>
        <input type="checkbox" data-ov-role="${r.id}" ${allowed ? "checked" : ""} ${always ? "disabled" : ""} />`;
      ovBox.appendChild(lbl);
    }
    card.appendChild(ovBox);

    const btns = document.createElement("div");
    btns.className = "rss-row";
    const saveBtn = document.createElement("button");
    saveBtn.className = "rss-btn";
    saveBtn.textContent = T("Save Channel & Permissions", "Enregistrer le salon et les permissions");
    saveBtn.onclick = async () => {
      const overrides = [];
      ovBox.querySelectorAll("input[data-ov-role]").forEach((cb) => {
        if (!cb.disabled && cb.checked) {
          overrides.push({ role_id: cb.dataset.ovRole, allow_view: true, allow_send: null });
        }
      });
      try {
        await api("PUT", `/api/server/channels/${encodeURIComponent(ch.room_id)}`, {
          name: document.getElementById("rss-c-name").value.trim(),
          topic: document.getElementById("rss-c-topic").value.trim(),
          private: document.getElementById("rss-c-priv").checked,
          events_default: parseInt(document.getElementById("rss-c-send").value, 10),
          overrides,
        });
        showToast(T("Channel permissions saved!", "Permissions du salon enregistrées !"));
        await refreshState();
      } catch (e) {
        showToast(e.message, true);
      }
    };
    btns.appendChild(saveBtn);

    if (!ch.is_space && ch.alias !== "#general:rayelinux.com") {
      const delBtn = document.createElement("button");
      delBtn.className = "rss-btn danger";
      delBtn.textContent = T("Remove Channel", "Supprimer le salon");
      delBtn.onclick = async () => {
        if (!confirm(T(`Remove channel "#${ch.name}" from Raye Community?`, `Supprimer le salon « #${ch.name} » ?`))) return;
        try {
          await api("DELETE", `/api/server/channels/${encodeURIComponent(ch.room_id)}`);
          selectedChannelId = null;
          showToast(T("Channel removed", "Salon supprimé"));
          await refreshState();
        } catch (e) {
          showToast(e.message, true);
        }
      };
      btns.appendChild(delBtn);
    }
    card.appendChild(btns);
    right.appendChild(card);
  }

  function renderModal() {
    if (!modalEl || !state) return;
    modalEl.innerHTML = "";
    const modal = document.createElement("div");
    modal.id = "rss-modal";

    const top = document.createElement("div");
    top.className = "rss-topbar";
    const tabs = document.createElement("div");
    tabs.className = "rss-tabs";
    for (const [id, label] of [
      ["roles", "🛡️ " + T("Roles & Members", "Rôles & Membres")],
      ["channels", "# " + T("Channels & Permissions", "Salons & Permissions")],
    ]) {
      const b = document.createElement("button");
      b.className = "rss-tab" + (activeTab === id ? " active" : "");
      b.textContent = label;
      b.onclick = () => { activeTab = id; renderModal(); };
      tabs.appendChild(b);
    }
    const close = document.createElement("button");
    close.className = "rss-close";
    close.textContent = "×";
    close.onclick = closeModal;
    top.appendChild(tabs);
    top.appendChild(close);
    modal.appendChild(top);

    const body = document.createElement("div");
    body.className = "rss-body";
    const left = document.createElement("div");
    left.className = "rss-left";
    const right = document.createElement("div");
    right.className = "rss-right";

    if (activeTab === "roles") renderRolesTab(left, right);
    else renderChannelsTab(left, right);

    body.appendChild(left);
    body.appendChild(right);
    modal.appendChild(body);
    modalEl.appendChild(modal);
  }

  function closeModal() {
    if (modalEl) {
      modalEl.remove();
      modalEl = null;
    }
  }

  async function openModal() {
    if (modalEl) return;
    modalEl = document.createElement("div");
    modalEl.id = "rss-overlay";
    modalEl.addEventListener("click", (e) => { if (e.target === modalEl) closeModal(); });
    modalEl.innerHTML = `<div style="color:#fff;font-weight:600">${T("Loading Server Settings...", "Chargement des paramètres du serveur...")}</div>`;
    document.body.appendChild(modalEl);
    try {
      await refreshState();
    } catch (e) {
      closeModal();
      showToast(e.message, true);
    }
  }

  async function boot() {
    try {
      const meRes = await fetch("/api/me", { cache: "no-store" });
      if (!meRes.ok) return;
      const me = await meRes.json();
      if (!me || me.banned || !me.csrf) return;
      csrfToken = me.csrf;

      // Probe /api/server/state: only Admins & Raye Team see the Server Settings button.
      const stRes = await fetch("/api/server/state", { cache: "no-store" });
      if (!stRes.ok) return;
      state = await stRes.json();

      injectStyles();
      const mount = () => {
        if (document.getElementById("rss-trigger") || !document.body) return;
        const btn = document.createElement("button");
        btn.id = "rss-trigger";
        btn.type = "button";
        btn.innerHTML = `<span>⚙️</span><span>${T("Server Settings", "Paramètres du serveur")}</span>`;
        btn.onclick = openModal;
        document.body.appendChild(btn);
      };
      if (document.readyState === "loading") {
        document.addEventListener("DOMContentLoaded", mount, { once: true });
      } else {
        mount();
      }
    } catch { /* non-admin or signed out */ }
  }

  boot();
})();
