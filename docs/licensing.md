# Licensing boundaries

This is an engineering summary for planning, not legal advice. Have counsel confirm it before
any commercial launch or relicensing decision.

## What ships today

| Component | Where | License | Copyright |
|---|---|---|---|
| raye-community server (Rust), tools, QML desktop wrapper | this repository | GPL-3.0 (`LICENSE`) | Raye contributors |
| Web client: Cinny v4.12.8 plus `deploy/cinny-raye.patch` | built by `deploy/build-cinny.sh` | AGPL-3.0-only (Cinny) | Cinny authors; Raye for the patch |
| folds, matrix-js-sdk and other npm dependencies | Cinny `package-lock.json` | Their own (Apache-2.0, MIT…) | Their authors |
| Tuwunel homeserver | separate package | Apache-2.0 | Tuwunel authors |

## Obligations that follow

- **Web client (AGPL-3.0).** Everyone who uses the client over the network must be offered its
  complete corresponding source: upstream Cinny at the pinned commit, plus
  `deploy/cinny-raye.patch`, `deploy/brand-cinny.py`, `deploy/matrix-web/*` and the build script.
  This repository being public covers that today. If it ever becomes private, publish those
  files somewhere and link them from the About page. Every Raye change in the patch, including
  Raye Plus, badge and Sparks screens, is AGPL as long as it modifies Cinny.
- **Server and desktop wrapper (GPL-3.0).** Source is owed to anyone the binaries are
  distributed to (Raye Linux packages, desktop builds). Running the server privately to provide
  a service does not trigger distribution under GPL-3.0. The project still publishes it.
- Keep every existing license notice, `LICENSE` file and copyright header. Never strip
  attribution from Cinny or the dependencies.

## Room for proprietary work (if ever chosen)

- **Separate services over a network API.** A billing service, payment-provider integration,
  analytics or hosted media services can be new programs written from scratch. They would talk to
  raye-community over HTTP and could be licensed as Raye decides. The entitlement boundary
  already allows this: such a service only has to write `subscriptions` rows (`source =
  'provider'`). It never links into the GPL server or the AGPL client.
- **Relicensing Raye-owned code.** Only code whose copyright Raye fully owns can be relicensed,
  and only with every contributor's agreement or a contributor license agreement. Releases
  already published under the GPL stay available under the GPL.
- **A proprietary frontend** would have to be a clean-room implementation. It could not derive
  from Cinny's source or from `cinny-raye.patch`. It would:
  - use its own component library (or permissively licensed ones);
  - talk to Matrix through matrix-js-sdk (Apache-2.0) or the client-server API;
  - talk to raye-community through its documented HTTP and WebSocket API.

  The Raye voice engine (`features/raye-voice` in the patch) is currently AGPL as part of the
  patch. Reusing it would need either a rewrite, or its authors relicensing their own code.
  Estimate: several person-months; not started.

## Branding

The names Raye, Raye Community, Raye Plus and Raye Sparks, the Raye logo and the badge artwork
are trademarks and brand assets, separate from the code licenses. The GPL and AGPL do not grant
trademark rights. Discord's names, logos and assets are not used anywhere.
