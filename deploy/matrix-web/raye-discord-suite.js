"use strict";

// Raye Community Discord-style Direct Messages (DMs) + P2P Voice/Video/Screen Share
// (Media flows directly peer-to-peer hosted by the PC that started the call — zero server media load.)
(function initRayeDiscordSuite() {
  const ICE_SERVERS = [
    { urls: "stun:stun.l.google.com:19302" },
    { urls: "stun:stun1.l.google.com:19302" },
    { urls: "stun:stun.cloudflare.com:3478" },
  ];

  const isFr = (navigator.language || "").toLowerCase().startsWith("fr");
  const T = (en, fr) => (isFr ? fr : en);

  let csrfToken = null;
  let meUser = null;
  let dmDrawerEl = null;
  let dmList = [];
  let dmMembers = [];
  let dmSearch = "";
  let activeCallsMap = {};

  // Active P2P Call State
  let callState = {
    active: false,
    roomKey: null,
    roomLabel: "",
    ws: null,
    selfPeer: null,
    hostId: null,
    peers: {},        // peer_id -> { info, pc, stream, audioEl }
    localAudio: null, // MediaStream (mic)
    localVideo: null, // MediaStream (camera)
    localScreen: null,// MediaStream (screen share)
    muted: false,
    videoOn: false,
    screenOn: false,
    docked: false,
    screenQuality: "1080p60",
    expandedPeerId: null,
  };

  function currentRoomKey() {
    const h = (location.hash || "").replace(/^#\/?/, "");
    const parts = h.split("/").filter(Boolean);
    if (parts.length >= 2) return decodeURIComponent(parts[parts.length - 1]);
    if (parts.length === 1) return decodeURIComponent(parts[0]);
    return "general";
  }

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
    if (!res.ok) throw new Error(`HTTP ${res.status}`);
    return res.json();
  }

  function injectStyles() {
    if (document.getElementById("rds-styles")) return;
    const s = document.createElement("style");
    s.id = "rds-styles";
    s.textContent = `
      /* Discord-like dark surface polish */
      body { background: #1e1f22 !important; }
      #rds-dock {
        position: fixed; bottom: 14px; right: 16px; z-index: 960;
        display: inline-flex; align-items: center; gap: 6px;
        background: #232428; border: 1px solid rgba(255,255,255,0.1);
        border-radius: 12px; padding: 6px 8px;
        box-shadow: 0 8px 28px rgba(0,0,0,0.55);
        font-family: Inter, -apple-system, BlinkMacSystemFont, 'Segoe UI', sans-serif;
      }
      .rds-pill {
        display: inline-flex; align-items: center; gap: 6px;
        background: #2b2d31; color: #e3e5e8; border: none; border-radius: 8px;
        padding: 7px 11px; font-size: 12.5px; font-weight: 600; cursor: pointer;
        transition: background 120ms ease, transform 100ms ease;
      }
      .rds-pill:hover { background: #383a40; }
      .rds-pill.primary { background: #7b3cff; color: var(--raye-accent-on, #fff); }
      .rds-pill.primary:hover { background: #8d55ff; }
      .rds-pill.green { background: #23a55a; color: #fff; }
      .rds-pill.danger { background: #da373c; color: #fff; }
      .rds-badge {
        background: #23a55a; color: #fff; font-size: 11px; font-weight: 700;
        border-radius: 999px; padding: 1px 6px;
      }
      /* DM Drawer */
      #rds-dm-overlay {
        position: fixed; inset: 0; z-index: 2147482000;
        background: rgba(0,0,0,0.62); backdrop-filter: blur(4px);
        display: flex; align-items: center; justify-content: center; padding: 16px;
        font-family: Inter, -apple-system, BlinkMacSystemFont, 'Segoe UI', sans-serif;
        color: #f2f3f5;
      }
      #rds-dm-modal {
        width: min(460px, 95vw); max-height: 82vh;
        background: #2b2d31; border: 1px solid rgba(255,255,255,0.1);
        border-radius: 14px; display: flex; flex-direction: column; overflow: hidden;
        box-shadow: 0 24px 60px rgba(0,0,0,0.7);
      }
      .rds-dm-hdr {
        display: flex; align-items: center; justify-content: space-between;
        padding: 14px 16px; background: #1e1f22; border-bottom: 1px solid rgba(255,255,255,0.08);
        font-weight: 700; font-size: 15px;
      }
      .rds-dm-body { padding: 12px 14px; overflow-y: auto; display: flex; flex-direction: column; gap: 10px; }
      .rds-input {
        width: 100%; box-sizing: border-box; background: #1e1f22; color: #f2f3f5;
        border: 1px solid rgba(255,255,255,0.1); border-radius: 8px;
        padding: 9px 12px; font-size: 13.5px;
      }
      .rds-dm-row {
        display: flex; align-items: center; justify-content: space-between; gap: 10px;
        width: 100%; text-align: left; background: #313338; color: #f2f3f5;
        border: none; border-radius: 9px; padding: 9px 12px; cursor: pointer;
        font-size: 13.5px;
      }
      .rds-dm-row:hover { background: #3f4147; }
      /* Call Stage */
      #rds-call-stage {
        position: fixed; inset: 16px; z-index: 2147481000;
        background: #111214; border: 1px solid rgba(255,255,255,0.12);
        border-radius: 16px; display: flex; flex-direction: column; overflow: hidden;
        box-shadow: 0 24px 80px rgba(0,0,0,0.8);
        font-family: Inter, -apple-system, BlinkMacSystemFont, 'Segoe UI', sans-serif;
        color: #f2f3f5;
      }
      #rds-call-stage.docked {
        inset: auto 16px 68px auto; width: min(360px, 92vw); height: 220px;
      }
      .rds-call-top {
        display: flex; align-items: center; justify-content: space-between;
        padding: 10px 16px; background: #1e1f22; border-bottom: 1px solid rgba(255,255,255,0.08);
        font-size: 13px; font-weight: 600;
      }
      .rds-call-grid {
        flex: 1; padding: 14px; display: grid; gap: 12px; overflow: auto;
        grid-template-columns: repeat(auto-fit, minmax(260px, 1fr));
        align-content: center; justify-items: center;
      }
      #rds-call-stage.docked .rds-call-grid { padding: 8px; grid-template-columns: 1fr; }
      .rds-tile {
        position: relative; width: 100%; aspect-ratio: 16 / 9; max-height: 70vh;
        background: #1e1f22; border-radius: 12px; overflow: hidden;
        border: 2px solid rgba(255,255,255,0.08);
        display: flex; align-items: center; justify-content: center; cursor: pointer;
      }
      .rds-tile.expanded { grid-column: 1 / -1; max-height: 76vh; }
      .rds-tile video { width: 100%; height: 100%; object-fit: contain; background: #000; }
      .rds-tile-avatar {
        width: 72px; height: 72px; border-radius: 50%; background: #7b3cff;
        display: flex; align-items: center; justify-content: center;
        font-size: 26px; font-weight: 700; color: var(--raye-accent-on, #fff);
      }
      .rds-tile-label {
        position: absolute; left: 10px; bottom: 10px;
        background: rgba(0,0,0,0.68); padding: 4px 10px; border-radius: 8px;
        font-size: 12px; font-weight: 600; display: inline-flex; align-items: center; gap: 6px;
      }
      .rds-host-tag {
        background: #7b3cff; color: var(--raye-accent-on, #fff); font-size: 10px; font-weight: 700;
        padding: 1px 6px; border-radius: 4px; text-transform: uppercase;
      }
      .rds-call-bar {
        display: flex; align-items: center; justify-content: center; gap: 10px; flex-wrap: wrap;
        padding: 12px 16px; background: #1e1f22; border-top: 1px solid rgba(255,255,255,0.08);
      }
      @media (max-width: 720px) {
        #rds-dock { bottom: 64px; right: 10px; padding: 4px 6px; }
        .rds-pill { padding: 6px 9px; font-size: 12px; }
      }
    `;
    document.head.appendChild(s);
  }

  // --- Direct Messages UI ---------------------------------------------------

  async function openDmDrawer() {
    if (dmDrawerEl) return;
    dmDrawerEl = document.createElement("div");
    dmDrawerEl.id = "rds-dm-overlay";
    dmDrawerEl.onclick = (e) => { if (e.target === dmDrawerEl) closeDmDrawer(); };
    dmDrawerEl.innerHTML = `<div style="color:#fff;font-weight:600">${T("Loading Direct Messages...", "Chargement des messages privés...")}</div>`;
    document.body.appendChild(dmDrawerEl);
    try {
      const [dRes, mRes] = await Promise.all([
        api("GET", "/api/dm/list"),
        api("GET", "/api/dm/members"),
      ]);
      dmList = dRes.dms || [];
      dmMembers = mRes.members || [];
      renderDmDrawer();
    } catch {
      closeDmDrawer();
    }
  }

  function closeDmDrawer() {
    if (dmDrawerEl) { dmDrawerEl.remove(); dmDrawerEl = null; }
  }

  async function joinAndGoToRoom(roomId) {
    const token = localStorage.getItem("cinny_access_token");
    if (token) {
      try {
        await fetch("/_matrix/client/v3/join/" + encodeURIComponent(roomId), {
          method: "POST",
          headers: { Authorization: "Bearer " + token, "Content-Type": "application/json" },
          body: "{}",
        });
      } catch { /* already joined */ }
    }
    closeDmDrawer();
    location.hash = "#/direct/" + encodeURIComponent(roomId);
  }

  function renderDmDrawer() {
    if (!dmDrawerEl) return;
    dmDrawerEl.innerHTML = "";
    const modal = document.createElement("div");
    modal.id = "rds-dm-modal";

    const hdr = document.createElement("div");
    hdr.className = "rds-dm-hdr";
    hdr.innerHTML = `<span>💬 ${T("Direct Messages", "Messages privés")}</span>`;
    const xBtn = document.createElement("button");
    xBtn.className = "rds-pill";
    xBtn.textContent = "×";
    xBtn.onclick = closeDmDrawer;
    hdr.appendChild(xBtn);
    modal.appendChild(hdr);

    const body = document.createElement("div");
    body.className = "rds-dm-body";

    const input = document.createElement("input");
    input.className = "rds-input";
    input.placeholder = T("Search a member to message...", "Rechercher un membre...");
    input.value = dmSearch;
    input.oninput = () => { dmSearch = input.value; renderDmDrawer(); };
    body.appendChild(input);

    if (dmList.length && !dmSearch.trim()) {
      const lbl = document.createElement("div");
      lbl.style.cssText = "font-size:11px;font-weight:700;color:#949ba4;text-transform:uppercase;margin-top:4px";
      lbl.textContent = T("Recent Conversations", "Conversations récentes");
      body.appendChild(lbl);
      for (const dm of dmList) {
        const row = document.createElement("button");
        row.className = "rds-dm-row";
        row.innerHTML = `<span><strong>${dm.other_name}</strong></span><span style="font-size:12px;color:#949ba4">${T("Open", "Ouvrir")} →</span>`;
        row.onclick = () => joinAndGoToRoom(dm.room_id);
        body.appendChild(row);
      }
    }

    const mlbl = document.createElement("div");
    mlbl.style.cssText = "font-size:11px;font-weight:700;color:#949ba4;text-transform:uppercase;margin-top:6px";
    mlbl.textContent = T("Start a Private Message", "Nouveau message privé");
    body.appendChild(mlbl);

    const q = dmSearch.trim().toLowerCase();
    for (const m of dmMembers) {
      if (q && !m.name.toLowerCase().includes(q) && !m.mxid.toLowerCase().includes(q)) continue;
      const row = document.createElement("button");
      row.className = "rds-dm-row";
      row.innerHTML = `<span><strong>${m.name}</strong> <span style="font-size:11.5px;color:#949ba4">${m.mxid}</span></span><span style="color:#8d55ff;font-weight:700">${T("Message", "Écrire")}</span>`;
      row.onclick = async () => {
        row.disabled = true;
        try {
          const res = await api("POST", "/api/dm/open", { target_mxid: m.mxid });
          if (res && res.room_id) await joinAndGoToRoom(res.room_id);
        } catch (e) {
          alert(T("Could not open DM: ", "Impossible d'ouvrir le MP : ") + e.message);
          row.disabled = false;
        }
      };
      body.appendChild(row);
    }

    modal.appendChild(body);
    dmDrawerEl.appendChild(modal);
    input.focus();
  }

  // --- P2P WebRTC Voice / Video / Screen Share Engine -----------------------

  function getActiveLocalTracks() {
    const tracks = [];
    if (callState.localAudio) tracks.push(...callState.localAudio.getAudioTracks());
    if (callState.localScreen) {
      tracks.push(...callState.localScreen.getVideoTracks());
      tracks.push(...callState.localScreen.getAudioTracks());
    } else if (callState.localVideo) {
      tracks.push(...callState.localVideo.getVideoTracks());
    }
    return tracks;
  }

  function sendSignal(obj) {
    if (callState.ws && callState.ws.readyState === WebSocket.OPEN) {
      callState.ws.send(JSON.stringify(obj));
    }
  }

  function broadcastSelfState() {
    sendSignal({
      type: "state",
      muted: callState.muted,
      video: callState.videoOn,
      screen: callState.screenOn,
    });
  }

  async function tuneBitrate(pc) {
    for (const sender of pc.getSenders()) {
      if (sender.track && sender.track.kind === "video") {
        try {
          const params = sender.getParameters();
          if (!params.encodings || !params.encodings.length) params.encodings = [{}];
          params.encodings[0].maxBitrate = callState.screenOn ? 6_000_000 : 2_500_000;
          await sender.setParameters(params);
        } catch { /* ignore */ }
      }
    }
  }

  async function createPeerConnection(remotePeer, shouldOffer) {
    const pid = remotePeer.peer_id;
    if (callState.peers[pid] && callState.peers[pid].pc) {
      callState.peers[pid].pc.close();
    }
    const pc = new RTCPeerConnection({ iceServers: ICE_SERVERS });
    const remoteStream = new MediaStream();
    callState.peers[pid] = { info: remotePeer, pc, stream: remoteStream };

    for (const track of getActiveLocalTracks()) {
      pc.addTrack(track, new MediaStream([track]));
    }

    pc.onicecandidate = (e) => {
      if (e.candidate) {
        sendSignal({ type: "ice", to: pid, data: e.candidate });
      }
    };

    pc.ontrack = (e) => {
      for (const t of e.streams.length ? e.streams[0].getTracks() : [e.track]) {
        if (!remoteStream.getTracks().some((x) => x.id === t.id)) {
          remoteStream.addTrack(t);
        }
      }
      renderCallStage();
    };

    pc.onconnectionstatechange = () => {
      if (pc.connectionState === "failed" || pc.connectionState === "closed") {
        renderCallStage();
      }
    };

    if (shouldOffer) {
      const offer = await pc.createOffer({ offerToReceiveAudio: true, offerToReceiveVideo: true });
      await pc.setLocalDescription(offer);
      await tuneBitrate(pc);
      sendSignal({ type: "offer", to: pid, data: pc.localDescription });
    }
    renderCallStage();
  }

  async function renegotiateAll() {
    for (const [pid, slot] of Object.entries(callState.peers)) {
      const pc = slot.pc;
      if (!pc) continue;
      for (const sender of pc.getSenders()) {
        try { pc.removeTrack(sender); } catch { /* ignore */ }
      }
      for (const track of getActiveLocalTracks()) {
        pc.addTrack(track, new MediaStream([track]));
      }
      try {
        const offer = await pc.createOffer({ offerToReceiveAudio: true, offerToReceiveVideo: true });
        await pc.setLocalDescription(offer);
        await tuneBitrate(pc);
        sendSignal({ type: "offer", to: pid, data: pc.localDescription });
      } catch { /* ignore */ }
    }
    renderCallStage();
  }

  async function startCall(mode) {
    if (callState.active) {
      callState.docked = false;
      renderCallStage();
      return;
    }
    const roomKey = currentRoomKey();
    try {
      callState.localAudio = await navigator.mediaDevices.getUserMedia({
        audio: { echoCancellation: true, noiseSuppression: true, autoGainControl: true },
        video: false,
      });
    } catch {
      callState.localAudio = null;
      callState.muted = true;
    }

    if (mode === "video") {
      try {
        callState.localVideo = await navigator.mediaDevices.getUserMedia({
          video: { width: { ideal: 1280 }, height: { ideal: 720 }, frameRate: { ideal: 30 } },
          audio: false,
        });
        callState.videoOn = true;
      } catch { callState.videoOn = false; }
    } else if (mode === "screen") {
      await toggleScreenShare(true);
    }

    const proto = location.protocol === "https:" ? "wss:" : "ws:";
    const ws = new WebSocket(`${proto}//${location.host}/api/call/ws?room=${encodeURIComponent(roomKey)}`);
    callState.active = true;
    callState.roomKey = roomKey;
    callState.roomLabel = roomKey.replace(/^#/, "").replace(/:rayelinux\.com$/, "");
    callState.ws = ws;
    callState.peers = {};
    callState.docked = false;

    ws.onmessage = async (ev) => {
      let msg;
      try { msg = JSON.parse(ev.data); } catch { return; }
      if (msg.type === "welcome") {
        callState.selfPeer = msg.peer;
        callState.hostId = msg.host_id;
        broadcastSelfState();
        for (const p of msg.peers || []) {
          await createPeerConnection(p, true);
        }
        renderCallStage();
      } else if (msg.type === "peer-joined") {
        callState.hostId = msg.host_id;
        // Wait for the newly joined peer to send offer, create slot ready to receive
        await createPeerConnection(msg.peer, false);
      } else if (msg.type === "peer-left") {
        callState.hostId = msg.host_id;
        if (callState.selfPeer) callState.selfPeer.is_host = (callState.selfPeer.peer_id === msg.host_id);
        const slot = callState.peers[msg.peer_id];
        if (slot && slot.pc) slot.pc.close();
        delete callState.peers[msg.peer_id];
        renderCallStage();
      } else if (msg.type === "peer-state") {
        const slot = callState.peers[msg.peer.peer_id];
        if (slot) { slot.info = msg.peer; renderCallStage(); }
      } else if (msg.type === "offer") {
        let slot = callState.peers[msg.from];
        if (!slot) {
          await createPeerConnection({ peer_id: msg.from, name: "Member" }, false);
          slot = callState.peers[msg.from];
        }
        await slot.pc.setRemoteDescription(new RTCSessionDescription(msg.data));
        const ans = await slot.pc.createAnswer();
        await slot.pc.setLocalDescription(ans);
        await tuneBitrate(slot.pc);
        sendSignal({ type: "answer", to: msg.from, data: slot.pc.localDescription });
      } else if (msg.type === "answer") {
        const slot = callState.peers[msg.from];
        if (slot && slot.pc) {
          await slot.pc.setRemoteDescription(new RTCSessionDescription(msg.data));
        }
      } else if (msg.type === "ice") {
        const slot = callState.peers[msg.from];
        if (slot && slot.pc && msg.data) {
          try { await slot.pc.addIceCandidate(new RTCIceCandidate(msg.data)); } catch { /* ignore */ }
        }
      }
    };

    ws.onclose = () => {
      if (callState.active) leaveCall();
    };
    renderCallStage();
  }

  function toggleMute() {
    callState.muted = !callState.muted;
    if (callState.localAudio) {
      for (const t of callState.localAudio.getAudioTracks()) t.enabled = !callState.muted;
    }
    broadcastSelfState();
    renderCallStage();
  }

  async function toggleCamera() {
    if (callState.videoOn) {
      if (callState.localVideo) {
        callState.localVideo.getTracks().forEach((t) => t.stop());
        callState.localVideo = null;
      }
      callState.videoOn = false;
    } else {
      try {
        callState.localVideo = await navigator.mediaDevices.getUserMedia({
          video: { width: { ideal: 1280 }, height: { ideal: 720 }, frameRate: { ideal: 30 } },
          audio: false,
        });
        callState.videoOn = true;
      } catch (e) {
        alert(T("Camera unavailable: ", "Caméra indisponible : ") + e.message);
        return;
      }
    }
    broadcastSelfState();
    await renegotiateAll();
  }

  async function toggleScreenShare(initial) {
    if (callState.screenOn) {
      if (callState.localScreen) {
        callState.localScreen.getTracks().forEach((t) => t.stop());
        callState.localScreen = null;
      }
      callState.screenOn = false;
    } else {
      const qMap = {
        "720p30": { width: { ideal: 1280 }, height: { ideal: 720 }, frameRate: { ideal: 30 } },
        "1080p60": { width: { ideal: 1920 }, height: { ideal: 1080 }, frameRate: { ideal: 60 } },
        "source": { frameRate: { ideal: 60 } },
      };
      try {
        callState.localScreen = await navigator.mediaDevices.getDisplayMedia({
          video: qMap[callState.screenQuality] || qMap["1080p60"],
          audio: true,
        });
        callState.screenOn = true;
        const vTrack = callState.localScreen.getVideoTracks()[0];
        if (vTrack) {
          vTrack.onended = () => {
            if (callState.screenOn) toggleScreenShare(false);
          };
        }
      } catch {
        callState.screenOn = false;
        return;
      }
    }
    if (!initial) {
      broadcastSelfState();
      await renegotiateAll();
    }
  }

  function leaveCall() {
    callState.active = false;
    if (callState.ws) { try { callState.ws.close(); } catch { /* ignore */ } callState.ws = null; }
    for (const slot of Object.values(callState.peers)) {
      if (slot.pc) { try { slot.pc.close(); } catch { /* ignore */ } }
    }
    callState.peers = {};
    for (const s of [callState.localAudio, callState.localVideo, callState.localScreen]) {
      if (s) s.getTracks().forEach((t) => t.stop());
    }
    callState.localAudio = callState.localVideo = callState.localScreen = null;
    callState.videoOn = callState.screenOn = callState.muted = false;
    const stage = document.getElementById("rds-call-stage");
    if (stage) stage.remove();
    renderDock();
  }

  function renderCallStage() {
    let stage = document.getElementById("rds-call-stage");
    if (!callState.active) {
      if (stage) stage.remove();
      return;
    }
    if (!stage) {
      stage = document.createElement("div");
      stage.id = "rds-call-stage";
      document.body.appendChild(stage);
    }
    stage.className = callState.docked ? "docked" : "";
    stage.innerHTML = "";

    const top = document.createElement("div");
    top.className = "rds-call-top";
    const isHost = callState.selfPeer && callState.selfPeer.peer_id === callState.hostId;
    top.innerHTML = `<span>🟢 ${T("P2P Call", "Appel P2P")} — #${callState.roomLabel} ${isHost ? '<span class="rds-host-tag">HOST</span>' : ""}</span>`;
    const dockBtn = document.createElement("button");
    dockBtn.className = "rds-pill";
    dockBtn.textContent = callState.docked ? "⤢" : "—";
    dockBtn.onclick = () => { callState.docked = !callState.docked; renderCallStage(); };
    top.appendChild(dockBtn);
    stage.appendChild(top);

    const grid = document.createElement("div");
    grid.className = "rds-call-grid";

    // Self tile
    const selfStream = callState.localScreen || callState.localVideo;
    const selfTile = document.createElement("div");
    selfTile.className = "rds-tile" + (callState.expandedPeerId === "self" ? " expanded" : "");
    selfTile.onclick = () => {
      callState.expandedPeerId = callState.expandedPeerId === "self" ? null : "self";
      renderCallStage();
    };
    if (selfStream) {
      const v = document.createElement("video");
      v.autoplay = true;
      v.playsInline = true;
      v.muted = true;
      v.srcObject = selfStream;
      selfTile.appendChild(v);
    } else {
      const av = document.createElement("div");
      av.className = "rds-tile-avatar";
      av.textContent = ((meUser && meUser.name) || "U")[0].toUpperCase();
      selfTile.appendChild(av);
    }
    const sLbl = document.createElement("div");
    sLbl.className = "rds-tile-label";
    sLbl.innerHTML = `${(meUser && meUser.name) || T("You", "Vous")} ${callState.muted ? "🔇" : "🎙️"} ${callState.screenOn ? "🖥️" : ""} ${isHost ? '<span class="rds-host-tag">HOST</span>' : ""}`;
    selfTile.appendChild(sLbl);
    grid.appendChild(selfTile);

    // Remote peers
    for (const [pid, slot] of Object.entries(callState.peers)) {
      const tile = document.createElement("div");
      tile.className = "rds-tile" + (callState.expandedPeerId === pid ? " expanded" : "");
      tile.onclick = () => {
        callState.expandedPeerId = callState.expandedPeerId === pid ? null : pid;
        renderCallStage();
      };
      const hasVid = slot.stream && slot.stream.getVideoTracks().length > 0;
      if (hasVid) {
        const v = document.createElement("video");
        v.autoplay = true;
        v.playsInline = true;
        v.srcObject = slot.stream;
        tile.appendChild(v);
      } else {
        const av = document.createElement("div");
        av.className = "rds-tile-avatar";
        av.textContent = ((slot.info && slot.info.name) || "M")[0].toUpperCase();
        tile.appendChild(av);
        if (slot.stream && slot.stream.getAudioTracks().length > 0) {
          const au = document.createElement("audio");
          au.autoplay = true;
          au.srcObject = slot.stream;
          tile.appendChild(au);
        }
      }
      const pHost = pid === callState.hostId;
      const lbl = document.createElement("div");
      lbl.className = "rds-tile-label";
      lbl.innerHTML = `${(slot.info && slot.info.name) || "Member"} ${slot.info && slot.info.muted ? "🔇" : "🎙️"} ${slot.info && slot.info.screen ? "🖥️" : ""} ${pHost ? '<span class="rds-host-tag">HOST</span>' : ""}`;
      tile.appendChild(lbl);
      grid.appendChild(tile);
    }
    stage.appendChild(grid);

    // Controls bar
    const bar = document.createElement("div");
    bar.className = "rds-call-bar";

    const muteBtn = document.createElement("button");
    muteBtn.className = "rds-pill" + (callState.muted ? " danger" : "");
    muteBtn.textContent = callState.muted ? "🔇 " + T("Unmute", "Réactiver") : "🎙️ " + T("Mute", "Muet");
    muteBtn.onclick = toggleMute;

    const camBtn = document.createElement("button");
    camBtn.className = "rds-pill" + (callState.videoOn ? " primary" : "");
    camBtn.textContent = "📹 " + (callState.videoOn ? T("Stop Video", "Couper cam") : T("Camera", "Caméra"));
    camBtn.onclick = toggleCamera;

    const scrBtn = document.createElement("button");
    scrBtn.className = "rds-pill" + (callState.screenOn ? " green" : "");
    scrBtn.textContent = "🖥️ " + (callState.screenOn ? T("Stop Share", "Arrêter") : T("Share Screen", "Partager l'écran"));
    scrBtn.onclick = () => toggleScreenShare(false);

    const qSel = document.createElement("select");
    qSel.className = "rds-pill";
    qSel.innerHTML = `<option value="1080p60">1080p 60fps</option><option value="720p30">720p 30fps</option><option value="source">${T("Source", "Natif")}</option>`;
    qSel.value = callState.screenQuality;
    qSel.onchange = () => { callState.screenQuality = qSel.value; };

    const endBtn = document.createElement("button");
    endBtn.className = "rds-pill danger";
    endBtn.textContent = "📞 " + T("Leave", "Quitter");
    endBtn.onclick = leaveCall;

    bar.append(muteBtn, camBtn, scrBtn, qSel, endBtn);
    stage.appendChild(bar);
  }

  function renderDock() {
    let dock = document.getElementById("rds-dock");
    if (!dock && document.body) {
      dock = document.createElement("div");
      dock.id = "rds-dock";
      document.body.appendChild(dock);
    }
    if (!dock) return;
    dock.innerHTML = "";

    const dmBtn = document.createElement("button");
    dmBtn.className = "rds-pill";
    dmBtn.innerHTML = `💬 <span>${T("DMs", "MP")}</span>`;
    dmBtn.onclick = openDmDrawer;

    const rk = currentRoomKey();
    const inThisCall = (activeCallsMap[rk] || []).length;

    const voiceBtn = document.createElement("button");
    voiceBtn.className = "rds-pill" + (inThisCall > 0 || callState.active ? " green" : "");
    voiceBtn.innerHTML = `🎙️ <span>${callState.active ? T("In Call", "En appel") : T("Voice", "Vocal")}</span>` +
      (inThisCall > 0 ? `<span class="rds-badge">${inThisCall}</span>` : "");
    voiceBtn.onclick = () => startCall("voice");

    const vidBtn = document.createElement("button");
    vidBtn.className = "rds-pill";
    vidBtn.title = T("Video Call", "Appel vidéo");
    vidBtn.textContent = "📹";
    vidBtn.onclick = () => startCall("video");

    const scrBtn = document.createElement("button");
    scrBtn.className = "rds-pill";
    scrBtn.title = T("Share Screen (P2P)", "Partager l'écran (P2P)");
    scrBtn.textContent = "🖥️";
    scrBtn.onclick = () => startCall("screen");

    dock.append(dmBtn, voiceBtn, vidBtn, scrBtn);
  }

  async function pollActiveCalls() {
    try {
      const res = await api("GET", "/api/call/active");
      activeCallsMap = (res && res.calls) || {};
      renderDock();
    } catch { /* ignore */ }
  }

  async function boot() {
    try {
      const res = await fetch("/api/me", { cache: "no-store" });
      if (!res.ok) return;
      const me = await res.json();
      if (!me || me.banned) return;
      meUser = me;
      csrfToken = me.csrf;

      injectStyles();
      const mount = () => {
        renderDock();
        pollActiveCalls();
        window.setInterval(pollActiveCalls, 12000);
        window.addEventListener("hashchange", renderDock);
      };
      if (document.readyState === "loading") {
        document.addEventListener("DOMContentLoaded", mount, { once: true });
      } else {
        mount();
      }
    } catch { /* signed out */ }
  }

  boot();
})();
