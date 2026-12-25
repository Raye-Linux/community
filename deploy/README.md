# Putting Raye Community (Matrix) online

Complete production deployment and Discord cutover guide for Raye Community on Matrix.

## Architecture

- **Homeserver (`prod-01`):** `tuwunel.service` on `192.0.2.10:8008` (`server_name = "rayelinux.com"`, federation disabled, EdDSA JWT login enabled, local presence enabled, 32 MiB media limit). See `deploy/tuwunel.toml.example`.
- **Auth & SSO bridge (`prod-01`):** `raye-community.service` on `192.0.2.10:8790` — exchanges Raye Account tickets (`rc1.*`, including desktop D-Bus silent login and browser `prompt=none` silent SSO), issues short-lived Matrix JWTs (`POST /api/matrix/token`), passes short-lived Raye Account avatar tokens (`av1.*`) for automatic Matrix avatar sync, and exposes `GET /api/stats`.
- **Account server (`data-01`):** `raye-account-server` — issues `POST /v1/community/ticket` (desktop auto-connect), `GET /account/community/ticket?prompt=none` (browser silent SSO), and `GET /v1/community/avatar` (CORS-scoped Raye Account profile picture handoff).
- **Web client (`infra-01`):** Branded Cinny v4.12.8 built with `deploy/build-cinny.sh` and served at `/srv/raye-matrix/cinny/` via `deploy/nginx-matrix.conf` (E2EE via `matrix-sdk-crypto-wasm`, image uploads, encrypted DMs, Discord-style status/presence picker, Raye Night theme, clean sign-out handoff).
- **Bots (`prod-01`):**
  - `raye-matrix-assistant.service` (`@raye-assistant:rayelinux.com`): AI support assistant in `#help`, threads, `@mentions`, replies, and DMs (Claude primary + Ollama fallback, `support_facts.md` + `support_kb.json`).
  - `raye-matrix-staff.service` (`@raye-staff:rayelinux.com`): private support tickets (`!ticket`, `!claim`, `!priority`, `!close` with Markdown transcripts in `#ticket-logs`, `!reopen`, `!tickets`), full moderation (`!warn`, `!mute`, `!kick`, `!ban`, `!purge`, `!lock`/`!unlock`, `!announce`, `!whois`, `!sync-roles`), timed auto-unmute/unban, and `#server-logs` / `#bot-actions` audit logging.
  - `raye-matrix-sync.timer`: reconciles Raye Account roles, badges, mutes, bans, and private beta/team room memberships every 5 minutes.

## Deployment steps

1. **Account server (`data-01`):** Build and deploy `raye-account-server` with `/v1/community/ticket`, `prompt=none`, and `/v1/community/avatar`.
2. **Community bridge (`prod-01`):**
   - `cargo build --release --locked` and install to `/opt/raye/community/raye-community`.
   - Copy `tools/` and `bots/` to `/opt/raye/community/`.
   - Ensure `/etc/raye-community/server.env` has `RAYE_COMMUNITY_MATRIX_SEED` (matching Tuwunel's EdDSA public key).
   - Restart `raye-community.service` (runs migrations `0003_matrix.sql` and `0004_avatar.sql` automatically).
3. **Tuwunel (`prod-01`):**
   - Update `/etc/tuwunel/tuwunel.toml` from `deploy/tuwunel.toml.example` (ensure `max_request_size = "32 MiB"`, `[global.presence]` `allow_local = true`, and `well_known.client = "https://community.rayelinux.com"`).
   - Reload/restart `tuwunel.service`.
4. **Provision spaces, rooms, bots, and seed messages (`prod-01`):**
   - Log in the provisioning admin, `@raye-staff:rayelinux.com`, and `@raye-assistant:rayelinux.com` via JWT.
   - Run:
     ```sh
     RAYE_MATRIX_ADMIN_TOKEN=... python3 /opt/raye/community/tools/matrix-rooms.py provision \
       --homeserver http://127.0.0.1:8008 --domain rayelinux.com \
       --staff-bot @raye-staff:rayelinux.com --assistant-bot @raye-assistant:rayelinux.com
     RAYE_MATRIX_ADMIN_TOKEN=... python3 /opt/raye/community/tools/matrix-rooms.py seed \
       --homeserver http://127.0.0.1:8008 --domain rayelinux.com \
       --roadmap-json /opt/raye/site/tools/roadmap.json
     ```
5. **Cinny & Nginx (`infra-01`):**
   - Build Cinny on `claude` (`sh deploy/build-cinny.sh /tmp/cinny-dist`) and deploy `/tmp/cinny-dist` to `/srv/raye-matrix/cinny/` on `infra-01`.
   - Include `deploy/nginx-matrix.conf` in `/etc/nginx/sites-enabled/raye-community` and `deploy/nginx-matrix-discovery.conf` in `/etc/nginx/sites-enabled/rayelinux`.
   - `nginx -t && systemctl reload nginx`.
6. **Bots & Sync timer (`prod-01`):**
   - Install `deploy/raye-matrix-assistant.service`, `deploy/raye-matrix-staff.service`, `deploy/raye-matrix-sync.service`, and `deploy/raye-matrix-sync.timer` to `/etc/systemd/system/`.
   - Enable and start them (`systemctl enable --now raye-matrix-assistant raye-matrix-staff raye-matrix-sync.timer`).
   - Role guard: `RAYE_ROLE_GUARD=off|watch|on` (default `watch`, only logs) in `/etc/raye-community/matrix-sync.env` and `/etc/raye-community/staff-bot.env`. `on` needs `RAYE_MATRIX_STAFF_TOKEN` (an access token of `@raye-staff`) in `matrix-sync.env` to send its message. Other bots that hold a role go in `RAYE_ROLE_GUARD_SERVICE` (comma separated localparts).
7. **Desktop package (`raye-community`):**
   - Build and publish `raye-community` package with `raye-community-window` + updated `app/raye-community.qml` (tray, notifications, Qt6 load handling, and `org.raye.account` silent auto-connect).
8. **Replace Discord:**
   - Merge the `website` cutover branch (`feat/replace-discord-with-matrix`) so `rayelinux.com` points Community links, live member counters, and AI support referrals to `https://community.rayelinux.com`.
   - Post the migration announcement in Discord `#announcements`, lock Discord channels read-only, and disable `raye-discord-ai.service` once everyone has moved.
