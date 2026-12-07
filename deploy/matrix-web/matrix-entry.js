"use strict";

function defaultChannelHash(uid) {
  const domain = uid && uid.includes(":") ? uid.slice(uid.indexOf(":") + 1) : "rayelinux.com";
  const spaceAlias = encodeURIComponent("#raye-linux:" + domain);
  const generalAlias = encodeURIComponent("#general:" + domain);
  return "#/" + spaceAlias + "/" + generalAlias;
}

function isBlockedRoute(h) {
  return (
    h === "" ||
    h === "#" ||
    h === "#/" ||
    h === "#/home" ||
    h === "#/home/" ||
    h.startsWith("#/explore") ||
    h.startsWith("#/create") ||
    h.startsWith("#/direct/create") ||
    h.startsWith("#/inbox")
  );
}

function isRememberableChannel(h) {
  if (!h || isBlockedRoute(h)) return false;
  // Space channel route: #/<space>/<room> (at least two path segments)
  const parts = h.replace(/^#\/?/, "").split("/").filter(Boolean);
  return parts.length >= 2 && (parts[0].includes("raye-linux") || parts[0].startsWith("!"));
}

function openSignIn() {
  const keys = ["cinny_access_token", "cinny_device_id", "cinny_user_id", "cinny_hs_base_url"];
  if (!keys.every(key => localStorage.getItem(key))
      || localStorage.getItem("cinny_hs_base_url") !== location.origin) {
    location.replace("/matrix-sign-in");
    return false;
  }
  const uid = localStorage.getItem("cinny_user_id") || "";
  const lastKey = "raye_last_channel:" + uid;
  const h = location.hash || "";

  if (isRememberableChannel(h)) {
    try {
      localStorage.setItem(lastKey, h);
    } catch { /* ignore */ }
    return true;
  }

  // Route generic Cinny landing / explore / create / inbox paths straight to the last channel in Raye Community.
  if (isBlockedRoute(h)) {
    const saved = localStorage.getItem(lastKey);
    const target = saved && isRememberableChannel(saved) ? saved : defaultChannelHash(uid);
    location.replace("/cinny/" + target);
  }
  return true;
}

// Auto-accept official Raye Community invites (staff rooms, beta rooms, private tickets)
// so staff & members never see pending invites.
async function acceptOfficialInvites() {
  const token = localStorage.getItem("cinny_access_token");
  if (!token) return;
  try {
    const filter = encodeURIComponent(JSON.stringify({
      room: {
        timeline: { limit: 0 },
        state: { types: ["m.room.member"] },
        ephemeral: { types: [] },
        account_data: { types: [] },
      },
      presence: { types: [] },
      account_data: { types: [] },
    }));
    const res = await fetch("/_matrix/client/v3/sync?timeout=0&filter=" + filter, {
      headers: { Authorization: "Bearer " + token },
      cache: "no-store",
    });
    if (!res.ok) return;
    const data = await res.json();
    const invited = (data && data.rooms && data.rooms.invite) || {};
    const roomIds = Object.keys(invited);
    for (const roomId of roomIds) {
      const events = (invited[roomId] && invited[roomId].invite_state && invited[roomId].invite_state.events) || [];
      const official = events.some((ev) =>
        ev && typeof ev.sender === "string" &&
        (ev.sender.startsWith("@raye-admin:") || ev.sender.startsWith("@raye-staff:"))
      );
      if (!official) continue;
      try {
        await fetch("/_matrix/client/v3/join/" + encodeURIComponent(roomId), {
          method: "POST",
          headers: {
            Authorization: "Bearer " + token,
            "Content-Type": "application/json",
          },
          body: "{}",
          cache: "no-store",
        });
      } catch { /* non-fatal */ }
    }
  } catch { /* non-fatal */ }
}

// Keep avatar, display name, and roles automatically synced with Raye Account on every load.
async function keepProfileSynced() {
  const token = localStorage.getItem("cinny_access_token");
  const uid = localStorage.getItem("cinny_user_id");
  if (!token || !uid) return;
  try {
    const meRes = await fetch("/api/me", { cache: "no-store" });
    if (!meRes.ok) return;
    const me = await meRes.json();
    if (!me || me.banned || !me.csrf) return;
    const key = "raye_matrix_avatar_etag:" + uid;
    const prev = localStorage.getItem(key) || null;
    const syncRes = await fetch("/api/matrix/sync-profile", {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        "x-raye-csrf": me.csrf,
      },
      body: JSON.stringify({ matrix_token: token, previous_avatar_etag: prev }),
      cache: "no-store",
    });
    if (!syncRes.ok) return;
    const data = await syncRes.json();
    if (data && data.avatar_etag) {
      localStorage.setItem(key, data.avatar_etag);
    } else if (data && !data.avatar_etag) {
      localStorage.removeItem(key);
    }
  } catch {
    // Non-fatal background sync.
  }
}

if (openSignIn()) {
  keepProfileSynced().then(acceptOfficialInvites);
}
window.addEventListener("hashchange", openSignIn);
