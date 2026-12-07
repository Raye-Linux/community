# Native voice / DMs / P2P / Discord-style UI — progress log (branch `feat/native-voice-p2p`)

Resume notes. Toolchains: `. ~/.cache/raye-dev/env.sh`.

**Dev tree.** The Cinny dev tree is `~/.cache/raye-dev/cinny-dev`: commit `4cede79` is upstream
v4.12.8, and the working tree holds the full Raye patch. After editing, regenerate the patch:

```sh
cd ~/.cache/raye-dev/cinny-dev
git add -A -N src
git diff 4cede79 --binary -- src > <repo>/deploy/cinny-raye.patch
```

Then check it with `git apply --check` on a pristine `git archive 4cede79`.

Fast build: `npx vite build --base=/cinny/ --outDir DIR`, then copy `deploy/matrix-web/*` and run
`deploy/brand-cinny.py DIR`. The real pipeline is `deploy/build-cinny.sh`.

**Bench.** Start it with:

```sh
E2E_USERS=12 python3 tools/e2e/harness.py target/debug/raye-community ~/.cache/raye-dev/tuwunel.deb DIST OUT -- hold
```

Then run `node tools/e2e/tour.mjs OUT/context.json LABEL` (screenshots of every view), `run.mjs`
scenarios, or `diag-video.mjs CTX [late]`. Run the node scripts from `~/.cache/raye-dev/e2e`
(Playwright lives there).

## Verified facts (do not re-investigate)
- Type checking: upstream Cinny 4.12.8 does not type-check with its pinned TypeScript 4.9 against
  matrix-js-sdk 41 (hundreds of TS2614/TS7006 errors). Filtered for those classes, the baseline is
  77 errors, all in upstream files or older patch files (`RayeChannelBanner`, user-profile). Keep
  it at 77.
- Matrix `createRoom`, `invite` and `publicRooms` are blocked at nginx and in Tuwunel
  (`allow_creation = false`). DMs and group DMs are created by the server (`/api/dm/*`).
  `DirectCreate` now goes through `/api/dm/open`.
- Glare: when both sides offered at link creation, the polite side rolled back its first offer,
  and Chromium then dropped the SCTP transport of the pre-negotiated data channel. Late joiners
  got no track map (no video), and their audio never reached the others. Fixed in
  `peerManager.ts`: the polite side waits for the first remote offer, with a 3 s fallback.
  Verified with `diag-video.mjs late`.
- Distributed forwarding (`hybrid_forward`) needs relays with RTT ≤ 120 ms and no CPU limit. On
  one laptop, 8 video clients measure ~500 ms RTT and are CPU-limited, so the planner (correctly)
  keeps direct mesh. Forwarding and failover were NOT exercised end to end this session; the
  planner is covered by unit tests in `src/topology.rs`. It needs a multi-machine bench.

## Status
- [x] Backend: topology, permissions, signaling authorization, ICE/TURN, metrics, ring, group DMs
  (earlier sessions).
- [x] Admin-only server, channel, category and role management. Test
  `only_administrators_manage_the_server` (11 endpoints; verified failing when the guard is
  disabled).
- [x] Entitlements, badges, Sparks: `src/entitlements.rs`, migration 0008,
  `tests/entitlements.rs`. Guards verified failing when disabled. See `docs/raye-plus.md`.
- [x] UI shell:
  - 72 px rail (home + communities only);
  - channel list with `#` and locked `#`, Discord-style unread pip, hover-only "+", admin context
    menus, drag and drop;
  - 48 px headers with inline topic;
  - member list grouped by role, with an Offline group, 240 px;
  - user bar with status menu and gear, plus voice panel, both in normal flow.
- [x] Design tokens: `raye` contract in `src/colors.css.ts` (rail, nav, chat, input, hover,
  selected, divider, muted text, presence, stage, tile), Raye Night and Raye Day themes, themed
  scrollbars and range inputs.
- [x] Settings: full-window layer with grouped navigation; Voice & Video (devices, mic test,
  sensitivity, PTT, noise suppression, echo cancellation, AGC, camera preview, screen quality);
  P2P & Network (relay consent and cap, TURN privacy, live statistics); Raye Plus.
- [x] Server settings: full-window layer (overview with Sparks switch, roles editor, members and
  role chips, channels, statistics); create/edit channel and category dialogs; in-app confirm
  dialog.
- [x] DMs: Friends page (online, all, pending, blocked via the Matrix ignore list, add friend);
  quick switcher from "Find or start a conversation"; presence on DM avatars; group DM member
  count.
- [x] Call stage: dark stage, hover tile controls, auto-spotlight of screen shares, round toolbar
  with device and quality menus, fullscreen, side chat.
- [x] Profiles: badge row, member-since date, Message button in the popover.
- [ ] Planned: profile editor (banners, colors, decorations); Spark level perks; upload quotas
  and resumable uploads; 120 fps and AV1 presets; badge admin screen. See `docs/raye-plus.md`.
- [ ] Not verified here: KDE Plasma/Wayland/X11 desktop wrapper and PipeWire capture (only
  headless Chromium); 125/150/200 % scaling beyond the 1.25 tour shot; multi-machine
  forwarding and failover.

## Test results (this session)
- `cargo test --locked`: all green (56 tests across lib, api, calls, entitlements, matrix, ws).
- E2E (12-user bench):
  - mesh:4 audio and video: connected in about 3.5 s, 0 bytes of media through the server;
  - dm: UI open, incoming call, call connected in 2.5 s, decline, missed call, history;
  - crud: voice channel created, reorder persisted, member create refused with 403;
  - failover:8: see above.
- Tour (`OUT/tour/after`, 26 views): no horizontal overflow, composer always visible, no legacy
  overlay elements.

## Proprietary client (2026-12-07)
The replacement client lives in `~/raye/community-client` (private, remote
`Raye-Linux/community-client`, not pushed). Its README holds the status and the Cinny removal
plan. Cinny stays deployed until that client passes acceptance; administration UI and key
backup are the main gaps. Storage lifecycle server side: `src/media.rs` (see `docs/raye-plus.md`).

## Handoff
See `~/raye/community-client/docs/HANDOFF.md` (2026-12-07): encryption recovery and the storage purge are verified; next are the administration UI (Sonnet) and streaming uploads (Opus).

## Platform Safety Phase A
- Backend commit adds `migrations/0010_platform_safety.sql` and `src/platform.rs`.
- Platform roles are separate from community roles; owner is `RAYE_PLATFORM_OWNER_ID`, not a username.
- Global suspensions/bans revoke sessions and are checked by `Viewer`/`Member` on all API paths.
- Cases, appeals, separate platform report routes and append-only `mod_log` trigger are present.
- Tests: `cargo test --locked --test platform` (3/3), full suite 62 tests green.
- Safety Center UI and scoped community-sanction migration remain for the next checkpoint; see `docs/platform-safety.md`.
