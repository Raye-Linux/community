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
  joiningRooms: FR ? "Ouverture des salons…" : "Joining community rooms…",
  unavailable: FR ? "La connexion Matrix est indisponible." : "Matrix sign-in is unavailable.",
  failed: FR ? "Impossible de se connecter à Raye Community. Veuillez réessayer." : "Could not sign in to Raye Community. Please try again.",
  banned: FR ? "Votre compte est suspendu sur Raye Community." : "Your account is currently suspended from Raye Community.",
};

if (button) button.textContent = L.btn;
if (statusLine && !new URLSearchParams(location.search).has("complete")) {
  statusLine.textContent = L.prompt;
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

async function syncAvatar(session, grant, profileBase) {
  const key = "raye_matrix_avatar_etag:" + session.user_id;
  const previous = localStorage.getItem(key);
  if (!grant.avatar_etag) {
    if (previous) {
      try {
        await json(profileBase + "/avatar_url", "PUT", { avatar_url: "" }, {
          Authorization: "Bearer " + session.access_token,
        });
        if (typeof localStorage.removeItem === "function") localStorage.removeItem(key);
      } catch { /* non-fatal */ }
    }
    return;
  }
  if (previous === grant.avatar_etag || !grant.avatar_url || !grant.avatar_token) {
    return;
  }
  try {
    const imgRes = await fetch(grant.avatar_url, {
      headers: { Authorization: "Bearer " + grant.avatar_token },
      cache: "no-store",
    });
    if (!imgRes.ok) return;
    const blob = await imgRes.blob();
    const uploadRes = await fetch("/_matrix/media/v3/upload?filename=avatar.png", {
      method: "POST",
      headers: {
        Authorization: "Bearer " + session.access_token,
        "Content-Type": blob.type || "image/png",
      },
      body: blob,
      cache: "no-store",
    });
    if (!uploadRes.ok) return;
    const uploaded = await uploadRes.json();
    if (!uploaded || !uploaded.content_uri) return;
    await json(profileBase + "/avatar_url", "PUT", { avatar_url: uploaded.content_uri }, {
      Authorization: "Bearer " + session.access_token,
    });
    localStorage.setItem(key, grant.avatar_etag);
  } catch {
    // Non-fatal: keep sign-in working even if avatar upload fails temporarily.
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
    const profile = "/_matrix/client/v3/profile/" + encodeURIComponent(session.user_id);
    try {
      await json(profile + "/displayname", "PUT", { displayname: grant.display_name }, {
        Authorization: "Bearer " + session.access_token,
      });
    } catch {
      statusLine.textContent = "Signed in. Your Matrix display name could not be updated.";
      await new Promise(resolve => setTimeout(resolve, 1200));
    }

    await syncAvatar(session, grant, profile);

    if (grant.first_sign_in && Array.isArray(grant.rooms) && grant.rooms.length) {
      statusLine.textContent = L.joiningRooms;
      const domain = session.user_id.slice(session.user_id.indexOf(":") + 1);
      const targets = [...grant.rooms, ...(Array.isArray(grant.subspaces) ? grant.subspaces : [])];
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

    // Store Raye role & badges metadata locally for client UI hints.
    try {
      localStorage.setItem("raye_community_profile", JSON.stringify({
        user_id: session.user_id,
        display_name: grant.display_name,
        role: grant.role || "member",
        badges: grant.badges || [],
      }));
    } catch { /* ignore storage quota */ }

    // Cinny 4.12.8 setFallbackSession uses these four keys.
    localStorage.setItem("cinny_access_token", session.access_token);
    localStorage.setItem("cinny_device_id", session.device_id);
    localStorage.setItem("cinny_user_id", session.user_id);
    localStorage.setItem("cinny_hs_base_url", homeserver);
    store.removeItem("raye_community_signed_out");
    store.removeItem("raye_matrix_silent_tried");
    location.replace("/cinny/#/home/");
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
