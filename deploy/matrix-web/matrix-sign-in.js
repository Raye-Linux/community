"use strict";

const homeserver = "https://community.rayelinux.com";
const button = document.querySelector("#sign-in");
const statusLine = document.querySelector("#status");

async function json(path, method = "GET", body, headers = {}) {
  const response = await fetch(path, {
    method,
    headers: { "Content-Type": "application/json", ...headers },
    body: body === undefined ? undefined : JSON.stringify(body),
    cache: "no-store",
  });
  if (!response.ok) throw new Error(String(response.status));
  return response.json();
}

button.onclick = () => {
  sessionStorage.setItem("raye_matrix_signin", "1");
  location.assign("/auth/start");
};

if (new URLSearchParams(location.search).has("complete")) {
  completeSignIn();
}

async function completeSignIn() {
  history.replaceState(null, "", "/matrix-sign-in");
  button.disabled = true;
  statusLine.textContent = "Signing in…";
  try {
    if (location.origin !== homeserver) throw new Error("origin");
    const preferences = localStorage.getItem("settings");
    if (preferences === null) {
      localStorage.setItem("settings", JSON.stringify({ useSystemTheme: false, themeId: "dark-theme" }));
    }
    const account = await json("/api/me");
    const grant = await json("/api/matrix/token", "POST", {}, { "x-raye-csrf": account.csrf });
    const session = await json("/_matrix/client/v3/login", "POST", {
      type: "org.matrix.login.jwt",
      token: grant.token,
      initial_device_display_name: "Raye Community",
    });
    const profile = "/_matrix/client/v3/profile/" + encodeURIComponent(session.user_id);
    try {
      await json(profile + "/displayname", "PUT", { displayname: grant.display_name }, {
        Authorization: "Bearer " + session.access_token,
      });
    } catch {
      statusLine.textContent = "Signed in. Your Matrix display name could not be updated.";
      await new Promise(resolve => setTimeout(resolve, 1800));
    }

    if (grant.first_sign_in) {
      const domain = session.user_id.slice(session.user_id.indexOf(":") + 1);
      const failedRooms = [];
      for (const name of grant.rooms) {
        const alias = "#" + name + ":" + domain;
        try {
          await json("/_matrix/client/v3/join/" + encodeURIComponent(alias), "POST", {}, {
            Authorization: "Bearer " + session.access_token,
          });
        } catch {
          failedRooms.push(alias);
        }
      }
      if (failedRooms.length) {
        statusLine.textContent = "Signed in. Could not join: " + failedRooms.join(", ");
        await new Promise(resolve => setTimeout(resolve, 1800));
      }
    }

    // Cinny 4.12.8 setFallbackSession uses these four keys.
    localStorage.setItem("cinny_access_token", session.access_token);
    localStorage.setItem("cinny_device_id", session.device_id);
    localStorage.setItem("cinny_user_id", session.user_id);
    localStorage.setItem("cinny_hs_base_url", homeserver);
    location.replace("/cinny/#/home/");
  } catch (error) {
    statusLine.textContent = error.message === "404"
      ? "Matrix sign-in is unavailable."
      : "Could not sign in to Matrix. Please try again.";
    button.disabled = false;
  }
}
