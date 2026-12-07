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
  // Direct messages and the Friends page are restored on reload too.
  if (parts[0] === "direct") return parts.length === 1 || parts[1] !== "create";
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
        (ev.sender.startsWith("@raye-admin:") ||
          ev.sender.startsWith("@raye-staff:") ||
          ev.sender.startsWith("@provisioner:"))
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
    // Never pass a non-null previous_avatar_etag when the session has no avatar_etag,
    // so an older session can never wipe an already-synced Matrix avatar.
    const safePrev = me.avatar_etag ? prev : null;
    const syncRes = await fetch("/api/matrix/sync-profile", {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        "x-raye-csrf": me.csrf,
      },
      body: JSON.stringify({ matrix_token: token, previous_avatar_etag: safePrev }),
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

// Mobile phone detection + browser-specific "Add to Home Screen" guide.
(function initMobileInstallBanner() {
  const DISMISS_KEY = "raye_a2hs_dismissed_until";
  const DISMISS_TTL_MS = 7 * 24 * 60 * 60 * 1000;

  function isStandalone() {
    return (
      (window.matchMedia && window.matchMedia("(display-mode: standalone)").matches) ||
      window.navigator.standalone === true
    );
  }

  function detectDeviceAndBrowser() {
    const ua = navigator.userAgent || "";
    const isIOS =
      /iPhone|iPad|iPod/i.test(ua) ||
      (navigator.platform === "MacIntel" && navigator.maxTouchPoints > 1);
    const isAndroid = /Android/i.test(ua);
    const isPhone =
      isIOS ||
      isAndroid ||
      /Mobile|webOS|BlackBerry|IEMobile|Opera Mini/i.test(ua);
    if (!isPhone) return null;

    const isInApp =
      /FBAN|FBAV|Instagram|Line\/|MicroMessenger|Snapchat|TikTok|BytedanceWebview|Twitter|Discord/i.test(ua) ||
      (isAndroid && /; wv\)/i.test(ua));

    let browser = "other";
    let browserLabel = "your browser";

    if (isInApp) {
      browser = "inapp";
      browserLabel = isIOS ? "Safari" : "Chrome";
    } else if (isIOS) {
      if (/CriOS/i.test(ua)) {
        browser = "ios-chrome";
        browserLabel = "Chrome";
      } else if (/FxiOS/i.test(ua)) {
        browser = "ios-firefox";
        browserLabel = "Firefox";
      } else if (/EdgiOS/i.test(ua)) {
        browser = "ios-edge";
        browserLabel = "Edge";
      } else if (/OPiOS/i.test(ua)) {
        browser = "ios-opera";
        browserLabel = "Opera";
      } else if (/Safari/i.test(ua)) {
        browser = "ios-safari";
        browserLabel = "Safari";
      }
    } else if (isAndroid) {
      if (/SamsungBrowser/i.test(ua)) {
        browser = "android-samsung";
        browserLabel = "Samsung Internet";
      } else if (/Firefox/i.test(ua)) {
        browser = "android-firefox";
        browserLabel = "Firefox";
      } else if (/EdgA/i.test(ua)) {
        browser = "android-edge";
        browserLabel = "Edge";
      } else if (/OPR\//i.test(ua)) {
        browser = "android-opera";
        browserLabel = "Opera";
      } else if (navigator.brave && typeof navigator.brave.isBrave === "function") {
        browser = "android-brave";
        browserLabel = "Brave";
      } else if (/Chrome/i.test(ua)) {
        browser = "android-chrome";
        browserLabel = "Chrome";
      }
    }

    return { isIOS, isAndroid, isInApp, browser, browserLabel };
  }

  function getInstructions(info, isFr) {
    switch (info.browser) {
      case "inapp":
        return isFr
          ? `Ouvrez cette page dans ${info.browserLabel} (menu ⋮ / ⋯ → Ouvrir dans le navigateur), puis ajoutez-la à l'écran d'accueil.`
          : `Open this page in ${info.browserLabel} (tap ⋮ / ⋯ → Open in browser), then add it to your Home Screen.`;
      case "ios-safari":
        return isFr
          ? "Appuyez sur Partager (⎋) en bas de Safari, puis sur « Sur l'écran d'accueil »."
          : "Tap the Share button (⎋) at the bottom of Safari, then tap \"Add to Home Screen\".";
      case "ios-chrome":
        return isFr
          ? "Appuyez sur Partager (⎋) en haut à droite dans Chrome, puis sur « Sur l'écran d'accueil »."
          : "Tap the Share button (⎋) in Chrome's top-right bar, then tap \"Add to Home Screen\".";
      case "ios-firefox":
        return isFr
          ? "Appuyez sur le menu (☰) → Partager, puis sur « Sur l'écran d'accueil »."
          : "Tap the menu (☰) → Share, then tap \"Add to Home Screen\".";
      case "ios-edge":
        return isFr
          ? "Appuyez sur le menu (☰) → Partager, puis sur « Sur l'écran d'accueil »."
          : "Tap the menu (☰) → Share, then tap \"Add to Home Screen\".";
      case "ios-opera":
        return isFr
          ? "Appuyez sur Partager (⎋) dans la barre d'adresse, puis sur « Sur l'écran d'accueil »."
          : "Tap Share (⎋) in the address bar, then tap \"Add to Home Screen\".";
      case "android-samsung":
        return isFr
          ? "Dans Samsung Internet, appuyez sur le menu (☰) en bas à droite → « Ajouter la page à » → « Écran d'accueil »."
          : "In Samsung Internet, tap the menu (☰) at the bottom-right → \"Add page to\" → \"Home screen\".";
      case "android-firefox":
        return isFr
          ? "Dans Firefox, appuyez sur le menu (⋮) → « Installer » (ou « Ajouter à l'écran d'accueil »)."
          : "In Firefox, tap the menu (⋮) → \"Install\" (or \"Add to Home screen\").";
      case "android-edge":
        return isFr
          ? "Dans Edge, appuyez sur le menu (☰) en bas → « Ajouter au téléphone » → « Installer »."
          : "In Edge, tap the bottom menu (☰) → \"Add to phone\" → \"Install\".";
      case "android-opera":
        return isFr
          ? "Dans Opera, appuyez sur le menu (⋮) → « Ajouter à l'écran d'accueil »."
          : "In Opera, tap the menu (⋮) → \"Add to Home screen\".";
      case "android-brave":
        return isFr
          ? "Dans Brave, appuyez sur le menu (⋮) → « Ajouter à l'écran d'accueil » ou « Installer l'appli »."
          : "In Brave, tap the menu (⋮) → \"Add to Home screen\" or \"Install app\".";
      case "android-chrome":
        return isFr
          ? "Dans Chrome, appuyez sur le menu (⋮) en haut à droite → « Ajouter à l'écran d'accueil » ou « Installer l'application »."
          : "In Chrome, tap the menu (⋮) in the top-right → \"Add to Home screen\" or \"Install app\".";
      default:
        return isFr
          ? "Ouvrez le menu de votre navigateur et sélectionnez « Ajouter à l'écran d'accueil » pour l'utiliser comme une app."
          : "Open your browser menu and choose \"Add to Home screen\" to use Raye Community like an app.";
    }
  }

  if (isStandalone()) return;
  const info = detectDeviceAndBrowser();
  if (!info) return;

  try {
    const until = Number(localStorage.getItem(DISMISS_KEY) || "0");
    if (until > Date.now()) return;
  } catch { /* ignore */ }

  let deferredPrompt = null;
  let installBtn = null;

  window.addEventListener("beforeinstallprompt", (e) => {
    e.preventDefault();
    deferredPrompt = e;
    if (installBtn) {
      installBtn.style.display = "inline-flex";
    }
  });

  window.addEventListener("appinstalled", () => {
    const el = document.getElementById("raye-a2hs-banner");
    if (el) el.remove();
  });

  function mountBanner() {
    if (document.getElementById("raye-a2hs-banner")) return;
    if (!document.body) return;

    const isFr = (navigator.language || "").toLowerCase().startsWith("fr");
    const instructions = getInstructions(info, isFr);

    const banner = document.createElement("div");
    banner.id = "raye-a2hs-banner";
    banner.setAttribute("role", "region");
    banner.setAttribute("aria-label", isFr ? "Installer Raye Community" : "Install Raye Community");
    Object.assign(banner.style, {
      position: "fixed",
      left: "12px",
      right: "12px",
      bottom: "calc(12px + env(safe-area-inset-bottom, 0px))",
      zIndex: "2147483647",
      background: "linear-gradient(135deg, #1b1926 0%, #14131c 100%)",
      border: "1px solid rgba(141, 85, 255, 0.45)",
      borderRadius: "14px",
      padding: "12px 14px",
      boxShadow: "0 12px 32px rgba(0, 0, 0, 0.55)",
      color: "#f2f1f5",
      fontFamily: "Inter, -apple-system, BlinkMacSystemFont, 'Segoe UI', sans-serif",
      display: "flex",
      alignItems: "flex-start",
      gap: "12px",
    });

    const icon = document.createElement("img");
    icon.src = "/cinny/raye-logo.png";
    icon.alt = "Raye Community";
    Object.assign(icon.style, {
      width: "38px",
      height: "38px",
      borderRadius: "10px",
      flexShrink: "0",
      marginTop: "2px",
    });

    const body = document.createElement("div");
    Object.assign(body.style, {
      flex: "1",
      minWidth: "0",
    });

    const title = document.createElement("div");
    title.textContent = isFr
      ? `Installer Raye Community (${info.browserLabel})`
      : `Add Raye Community to Home Screen (${info.browserLabel})`;
    Object.assign(title.style, {
      fontWeight: "700",
      fontSize: "13.5px",
      lineHeight: "1.3",
      marginBottom: "4px",
      color: "#ffffff",
    });

    const desc = document.createElement("div");
    desc.textContent = instructions;
    Object.assign(desc.style, {
      fontSize: "12.5px",
      lineHeight: "1.4",
      color: "#c8c5d6",
    });

    const actions = document.createElement("div");
    Object.assign(actions.style, {
      marginTop: "8px",
      display: "flex",
      gap: "8px",
      alignItems: "center",
    });

    installBtn = document.createElement("button");
    installBtn.type = "button";
    installBtn.textContent = isFr ? "Installer l'application" : "Install App";
    Object.assign(installBtn.style, {
      display: deferredPrompt ? "inline-flex" : "none",
      alignItems: "center",
      justifyContent: "center",
      background: "#7b3cff",
      color: "#ffffff",
      border: "none",
      borderRadius: "8px",
      padding: "6px 12px",
      fontSize: "12.5px",
      fontWeight: "600",
      cursor: "pointer",
    });
    installBtn.addEventListener("click", async () => {
      if (!deferredPrompt) return;
      deferredPrompt.prompt();
      try {
        await deferredPrompt.userChoice;
      } catch { /* ignore */ }
      deferredPrompt = null;
      banner.remove();
    });

    actions.appendChild(installBtn);

    const closeBtn = document.createElement("button");
    closeBtn.type = "button";
    closeBtn.textContent = "×";
    closeBtn.setAttribute("aria-label", isFr ? "Fermer" : "Dismiss");
    Object.assign(closeBtn.style, {
      background: "transparent",
      border: "none",
      color: "#9d99b0",
      fontSize: "20px",
      lineHeight: "1",
      padding: "2px 4px",
      cursor: "pointer",
      flexShrink: "0",
    });
    closeBtn.addEventListener("click", () => {
      try {
        localStorage.setItem(DISMISS_KEY, String(Date.now() + DISMISS_TTL_MS));
      } catch { /* ignore */ }
      banner.remove();
    });

    body.appendChild(title);
    body.appendChild(desc);
    body.appendChild(actions);
    banner.appendChild(icon);
    banner.appendChild(body);
    banner.appendChild(closeBtn);
    document.body.appendChild(banner);
  }

  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", mountBanner, { once: true });
  } else {
    mountBanner();
  }
})();

// Notify open web, PWA, and desktop clients whenever a new Raye Community build is deployed.
(function initUpdateNotifier() {
  const CHECK_INTERVAL_MS = 3 * 60 * 1000;
  let initialBuild = null;
  let shownForBuild = null;

  async function fetchBuildId() {
    try {
      const res = await fetch("/cinny/version.json?t=" + Date.now(), { cache: "no-store" });
      if (!res.ok) return null;
      const data = await res.json();
      return data && data.build ? String(data.build) : null;
    } catch {
      return null;
    }
  }

  function showUpdateToast(newBuild) {
    if (shownForBuild === newBuild || !document.body) return;
    shownForBuild = newBuild;

    const existing = document.getElementById("raye-update-toast");
    if (existing) existing.remove();

    const isFr = (navigator.language || "").toLowerCase().startsWith("fr");
    const toast = document.createElement("div");
    toast.id = "raye-update-toast";
    toast.setAttribute("role", "status");
    Object.assign(toast.style, {
      position: "fixed",
      top: "calc(12px + env(safe-area-inset-top, 0px))",
      left: "50%",
      transform: "translateX(-50%)",
      zIndex: "2147483647",
      background: "linear-gradient(135deg, #211b33 0%, #161421 100%)",
      border: "1px solid rgba(141, 85, 255, 0.65)",
      borderRadius: "999px",
      padding: "8px 10px 8px 14px",
      boxShadow: "0 10px 28px rgba(0, 0, 0, 0.55)",
      color: "#f2f1f5",
      fontFamily: "Inter, -apple-system, BlinkMacSystemFont, 'Segoe UI', sans-serif",
      fontSize: "13px",
      display: "flex",
      alignItems: "center",
      gap: "10px",
      maxWidth: "calc(100vw - 24px)",
    });

    const msg = document.createElement("span");
    msg.textContent = isFr
      ? "Mise à jour Raye Community disponible"
      : "Raye Community update available";
    msg.style.fontWeight = "600";

    const reloadBtn = document.createElement("button");
    reloadBtn.type = "button";
    reloadBtn.textContent = isFr ? "Actualiser" : "Reload";
    Object.assign(reloadBtn.style, {
      background: "#7b3cff",
      color: "#ffffff",
      border: "none",
      borderRadius: "999px",
      padding: "5px 12px",
      fontSize: "12.5px",
      fontWeight: "600",
      cursor: "pointer",
      whiteSpace: "nowrap",
    });
    reloadBtn.addEventListener("click", () => {
      location.reload();
    });

    const closeBtn = document.createElement("button");
    closeBtn.type = "button";
    closeBtn.textContent = "×";
    closeBtn.setAttribute("aria-label", isFr ? "Fermer" : "Dismiss");
    Object.assign(closeBtn.style, {
      background: "transparent",
      border: "none",
      color: "#9d99b0",
      fontSize: "18px",
      lineHeight: "1",
      padding: "0 4px",
      cursor: "pointer",
    });
    closeBtn.addEventListener("click", () => toast.remove());

    toast.appendChild(msg);
    toast.appendChild(reloadBtn);
    toast.appendChild(closeBtn);
    document.body.appendChild(toast);
  }

  async function checkForUpdate() {
    const build = await fetchBuildId();
    if (!build) return;
    if (initialBuild === null) {
      initialBuild = build;
      return;
    }
    if (build !== initialBuild) {
      showUpdateToast(build);
    }
  }

  checkForUpdate();
  window.setInterval(checkForUpdate, CHECK_INTERVAL_MS);
  document.addEventListener("visibilitychange", () => {
    if (document.visibilityState === "visible") {
      checkForUpdate();
    }
  });
})();

// Crisp notification ping + mobile Service Worker Notification shim (Android Chrome & iOS PWA).
(function initNotificationPing() {
  const isDesktopApp = (navigator.userAgent || "").includes("RayeCommunityDesktop");
  let pingAudio = null;
  let lastPingAt = 0;

  function ensureAudio() {
    if (!pingAudio) {
      pingAudio = new Audio("/cinny/ping.wav");
      pingAudio.preload = "auto";
      pingAudio.volume = 0.85;
    }
    return pingAudio;
  }

  function playWebPing() {
    if (isDesktopApp) return; // Desktop wrapper plays native ping.wav via pw-play/paplay
    const now = Date.now();
    if (now - lastPingAt < 800) return;
    lastPingAt = now;
    try {
      const a = ensureAudio();
      a.currentTime = 0;
      const p = a.play();
      if (p && typeof p.catch === "function") p.catch(() => {});
    } catch { /* ignore */ }
    try {
      if (navigator.vibrate) navigator.vibrate([80, 40, 80]);
    } catch { /* ignore */ }
  }

  // Unlock audio & request notification permission on first user gesture (required on mobile browsers/PWAs).
  let unlocked = false;
  function onFirstGesture() {
    if (unlocked) return;
    unlocked = true;
    try {
      const a = ensureAudio();
      a.muted = true;
      const p = a.play();
      if (p && typeof p.then === "function") {
        p.then(() => {
          a.pause();
          a.currentTime = 0;
          a.muted = false;
        }).catch(() => { a.muted = false; });
      } else {
        a.muted = false;
      }
    } catch { /* ignore */ }
    try {
      if (typeof window.Notification === "function" && window.Notification.permission === "default") {
        window.Notification.requestPermission().catch(() => {});
      }
    } catch { /* ignore */ }
  }
  window.addEventListener("pointerdown", onFirstGesture, { once: true, passive: true });
  window.addEventListener("keydown", onFirstGesture, { once: true, passive: true });

  // Wrap window.Notification so every ping plays /cinny/ping.wav and falls back to
  // ServiceWorkerRegistration.showNotification() on mobile browsers where `new Notification()` throws.
  const NativeNotification = window.Notification;
  if (typeof NativeNotification !== "function") return;

  function RayeNotification(title, options) {
    const opts = Object.assign(
      {
        icon: "/cinny/raye-logo.png",
        badge: "/cinny/raye-logo.png",
        vibrate: [80, 40, 80],
        renotify: true,
        silent: false,
      },
      options || {}
    );
    playWebPing();
    try {
      return new NativeNotification(title, opts);
    } catch {
      // Android Chrome & iOS Home Screen PWAs require ServiceWorkerRegistration.showNotification()
      if (navigator.serviceWorker && navigator.serviceWorker.ready) {
        navigator.serviceWorker.ready
          .then((reg) => reg.showNotification(title, opts))
          .catch(() => {});
      }
      return {
        close() {},
        addEventListener() {},
        removeEventListener() {},
      };
    }
  }
  RayeNotification.prototype = NativeNotification.prototype;
  Object.defineProperty(RayeNotification, "permission", {
    get() { return NativeNotification.permission; },
  });
  RayeNotification.requestPermission = function (cb) {
    return NativeNotification.requestPermission(cb);
  };
  try {
    window.Notification = RayeNotification;
  } catch { /* ignore */ }
})();
