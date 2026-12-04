"use strict";

function openSignIn() {
  const keys = ["cinny_access_token", "cinny_device_id", "cinny_user_id", "cinny_hs_base_url"];
  if (!keys.every(key => localStorage.getItem(key))
      || localStorage.getItem("cinny_hs_base_url") !== location.origin) {
    location.replace("/matrix-sign-in");
  }
}

openSignIn();
window.addEventListener("hashchange", openSignIn);
