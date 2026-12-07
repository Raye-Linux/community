"use strict";

const homeserver = "https://community.rayelinux.com";
const button = document.querySelector("#sign-in");
const statusLine = document.querySelector("#status");
const lang = (typeof navigator !== "undefined" && navigator.language) || "en";
const ua = (typeof navigator !== "undefined" && navigator.userAgent) || "";
const FR = lang.toLowerCase().startsWith("fr");
const store = typeof sessionStorage !== "undefined"
  ? sessionStorage
  : { getItem: () => null, setItem: () => {}, removeItem: () => {} };

const L = {
  prompt: FR ? "Connectez-vous avec votre compte Raye." : "Sign in with your Raye account.",
  btn: FR ? "Se connecter avec Raye" : "Sign in with Raye",
  signingIn: FR ? "Connexion à Raye Community…" : "Signing in to Raye Community…",
  syncingProfile: FR ? "Synchronisation de votre profil Raye…" : "Syncing your Raye profile…",
  joiningRooms: FR ? "Ouverture des salons…" : "Joining community channels…",
  unavailable: FR ? "La connexion à Raye Community est indisponible." : "Raye Community sign-in is unavailable.",
  failed: FR ? "Impossible de se connecter à Raye Community. Veuillez réessayer." : "Could not sign in to Raye Community. Please try again.",
  banned: FR ? "Votre compte est suspendu sur Raye Community." : "Your account is currently suspended from Raye Community.",
};

if (button) button.textContent = L.btn;
if (statusLine && !new URLSearchParams(location.search).has("complete")) {
  statusLine.textContent = L.prompt;
}

async function dropStoresOfOtherDevice(userId, deviceId) {
  if (localStorage.getItem("cinny_user_id") === userId && localStorage.getItem("cinny_device_id") === deviceId) return;
  if (typeof indexedDB === "undefined" || !indexedDB.databases) return;
  const stale = (await indexedDB.databases())
    .map((db) => db.name)
    .filter((name) => name && (name.startsWith("matrix-js-sdk:") || name === "crypto-store" || name === "web-sync-store"));
  await Promise.all(stale.map((name) => new Promise((done) => {
    const req = indexedDB.deleteDatabase(name);
    req.onsuccess = req.onerror = req.onblocked = () => done();
  })));
}

async function json(path, method = "GET", body, headers = {}) {
  const response = await fetch(path, {
    method,
    headers: { "Content-Type": "application/json", ...headers },
    body: body === undefined ? undefined : JSON.stringify(body),
    cache: "no-store",
  });
  if (!response.ok) {
    const err = new Error(String(response.status));
    err.status = response.status;
    throw err;
  }
  return response.json();
}

function requestDesktopTicket(state) {
  return new Promise((resolve) => {
    let done = false;
    const finish = (ticket) => {
      if (done) return;
      done = true;
      clearTimeout(timer);
      if (typeof window !== "undefined") delete window.__rayeDesktopTicket;
      resolve(typeof ticket === "string" && ticket ? ticket : null);
    };
    const timer = setTimeout(() => finish(null), 5000);
    if (typeof window !== "undefined") window.__rayeDesktopTicket = finish;
    location.href = "raye-community-auth://ticket?state=" + encodeURIComponent(state);
  });
}

button.onclick = () => {
  store.removeItem("raye_community_signed_out");
  store.removeItem("raye_matrix_silent_tried");
  store.setItem("raye_matrix_signin", "1");
  location.assign("/auth/start");
};

async function syncProfileFromRayeAccount(session, account, grant) {
  const key = "raye_matrix_avatar_etag:" + session.user_id;
  const previous = localStorage.getItem(key) || null;
  try {
    const res = await json("/api/matrix/sync-profile", "POST", {
      matrix_token: session.access_token,
      previous_avatar_etag: previous,
    }, {
      "x-raye-csrf": account.csrf,
    });
    if (res && res.avatar_etag) {
      localStorage.setItem(key, res.avatar_etag);
    } else if (res && !res.avatar_etag && typeof localStorage.removeItem === "function") {
      localStorage.removeItem(key);
    }
    return;
  } catch {
    // Non-fatal: keep sign-in working if profile sync fails temporarily.
  }
}

async function completeSignIn() {
  history.replaceState(null, "", "/matrix-sign-in");
  button.disabled = true;
  statusLine.textContent = L.signingIn;
  try {
    if (location.origin !== homeserver) throw new Error("origin");
    const preferences = localStorage.getItem("settings");
    if (preferences === null) {
      localStorage.setItem("settings", JSON.stringify({ useSystemTheme: false, themeId: "dark-theme" }));
    }
    const account = await json("/api/me");
    if (account.banned) {
      statusLine.textContent = L.banned;
      button.disabled = false;
      return;
    }
    const grant = await json("/api/matrix/token", "POST", {}, { "x-raye-csrf": account.csrf });
    const session = await json("/_matrix/client/v3/login", "POST", {
      type: "org.matrix.login.jwt",
      token: grant.token,
      initial_device_display_name: ua.includes("RayeCommunityDesktop")
        ? "Raye Community Desktop"
        : "Raye Community Web",
    });
    statusLine.textContent = L.syncingProfile;
    await syncProfileFromRayeAccount(session, account, grant);

    if (Array.isArray(grant.rooms) && grant.rooms.length) {
      statusLine.textContent = L.joiningRooms;
      const domain = session.user_id.slice(session.user_id.indexOf(":") + 1);
      let joinedSet = new Set();
      try {
        const joinedRes = await json("/_matrix/client/v3/joined_rooms", "GET", undefined, {
          Authorization: "Bearer " + session.access_token,
        });
        if (joinedRes && Array.isArray(joinedRes.joined_rooms)) {
          joinedSet = new Set(joinedRes.joined_rooms);
        }
      } catch { /* fall back to attempting joins */ }

      const targets = [...grant.rooms, ...(Array.isArray(grant.subspaces) ? grant.subspaces : [])];
      if (grant.first_sign_in || joinedSet.size < targets.length) {
        const failedRooms = [];
        for (let i = 0; i < targets.length; i += 6) {
          const batch = targets.slice(i, i + 6);
          await Promise.all(batch.map(async (name) => {
            const alias = "#" + name + ":" + domain;
            try {
              await json("/_matrix/client/v3/join/" + encodeURIComponent(alias), "POST", {}, {
                Authorization: "Bearer " + session.access_token,
              });
            } catch {
              if (grant.rooms.includes(name)) failedRooms.push(alias);
            }
          }));
        }
        if (failedRooms.length) {
          statusLine.textContent = "Signed in. Could not join: " + failedRooms.join(", ");
          await new Promise(resolve => setTimeout(resolve, 1500));
        }
      }
    }

    // Store Raye role & badges metadata locally for client UI hints.
    try {
      localStorage.setItem("raye_community_profile", JSON.stringify({
        user_id: session.user_id,
        display_name: grant.display_name,
        role: grant.role || "member",
        badges: grant.badges || [],
      }));
    } catch { /* ignore storage quota */ }

    // Every JWT login is a new Matrix device: the encryption store of the
    // previous device must go, or Cinny fails with "the account in the store
    // doesn't match the account in the constructor".
    await dropStoresOfOtherDevice(session.user_id, session.device_id);
    // Cinny 4.12.8 setFallbackSession uses these four keys.
    localStorage.setItem("cinny_access_token", session.access_token);
    localStorage.setItem("cinny_device_id", session.device_id);
    localStorage.setItem("cinny_user_id", session.user_id);
    localStorage.setItem("cinny_hs_base_url", homeserver);
    store.removeItem("raye_community_signed_out");
    store.removeItem("raye_matrix_silent_tried");
    const domain = session.user_id.slice(session.user_id.indexOf(":") + 1);
    const spaceAlias = encodeURIComponent("#raye-linux:" + domain);
    const generalAlias = encodeURIComponent("#general:" + domain);
    const savedChannel = localStorage.getItem("raye_last_channel:" + session.user_id);
    const targetHash = savedChannel && savedChannel.startsWith("#/") ? savedChannel : "#/" + spaceAlias + "/" + generalAlias;
    location.replace("/cinny/" + targetHash);
  } catch (error) {
    statusLine.textContent = error.message === "404" ? L.unavailable : L.failed;
    button.disabled = false;
  }
}

async function boot() {
  const qs = new URLSearchParams(location.search);
  if (qs.has("signedout")) {
    store.setItem("raye_community_signed_out", "1");
    history.replaceState(null, "", "/matrix-sign-in");
    return;
  }
  if (qs.has("complete")) {
    await completeSignIn();
    return;
  }
  if (store.getItem("raye_community_signed_out") === "1") {
    return;
  }

  // 1. Already signed into community.rayelinux.com? Go straight into Matrix.
  try {
    const me = await json("/api/me");
    if (me && !me.banned) {
      await completeSignIn();
      return;
    }
  } catch { /* 401: not signed in yet */ }

  // 2. Raye Linux Desktop app: silently exchange a Raye Account D-Bus ticket.
  if (ua.includes("RayeCommunityDesktop")) {
    button.disabled = true;
    statusLine.textContent = L.signingIn;
    try {
      const st = await json("/api/auth/state", "POST", {});
      const ticket = st && st.state ? await requestDesktopTicket(st.state) : null;
      if (ticket) {
        await json("/api/auth/ticket", "POST", { ticket });
        await completeSignIn();
        return;
      }
    } catch { /* fall through to silent browser SSO or manual button */ }
    button.disabled = false;
    statusLine.textContent = L.prompt;
  }

  // 3. Browser silent SSO: check account.rayelinux.com without prompting for credentials.
  if (qs.get("silent") === "1") {
    history.replaceState(null, "", "/matrix-sign-in");
    return;
  }
  if (store.getItem("raye_matrix_silent_tried") === "1") {
    return;
  }
  store.setItem("raye_matrix_silent_tried", "1");
  store.setItem("raye_matrix_signin", "1");
  location.assign("/auth/start?silent=1");
}

if (typeof window !== "undefined") {
  boot();
} else if (new URLSearchParams(location.search).has("complete")) {
  completeSignIn();
}
