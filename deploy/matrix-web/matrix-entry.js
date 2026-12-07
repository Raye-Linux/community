"use strict";

function openSignIn() {
  const keys = ["cinny_access_token", "cinny_device_id", "cinny_user_id", "cinny_hs_base_url"];
  if (!keys.every(key => localStorage.getItem(key))
      || localStorage.getItem("cinny_hs_base_url") !== location.origin) {
    location.replace("/matrix-sign-in");
    return false;
  }
  // Route generic Cinny landing paths directly into the Raye Linux community space.
  const h = location.hash || "";
  if (h === "" || h === "#" || h === "#/" || h === "#/home" || h === "#/home/" || h.startsWith("#/explore") || h.startsWith("#/create")) {
    const uid = localStorage.getItem("cinny_user_id") || "";
    const domain = uid.includes(":") ? uid.slice(uid.indexOf(":") + 1) : "rayelinux.com";
    const spaceAlias = encodeURIComponent("#raye-linux:" + domain);
    const generalAlias = encodeURIComponent("#general:" + domain);
    location.replace("/cinny/#/" + spaceAlias + "/" + generalAlias);
  }
  return true;
}

// Keep avatar and display name automatically synced with Raye Account on every load.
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
  keepProfileSynced();
}
window.addEventListener("hashchange", openSignIn);
