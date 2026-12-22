# Raye Community

The chat of Raye Linux, signed in with a Raye account. The chat runs on a
[Matrix](https://matrix.org) server with its own web client; this repository
holds what Raye adds around it, and the desktop app.

- `src/` the server that turns a Raye account sign-in into a Matrix sign-in (Rust, PostgreSQL)
- `migrations/` its database
- `app/` the desktop app (Qt 6, QML), package `raye-community`
- `web/` the web client from before Matrix, with the order and colours of the roles
- `bots/` the support assistant and the staff bot (Python)
- `tools/` rooms, release notes and videos: scripts that keep the chat up to date
- `deploy/` how the server is set up. Its addresses are examples: put your own
- `docs/roles.md` roles and badges

## Build

    cargo build --release                         # the server
    cmake -S app -B build && cmake --build build  # the app

To build the package: `dpkg-buildpackage -b -us -uc`.

## Test

    cargo test
    python3 -m pytest bots
    node web/roles.test.js

## Packages and help

Package: `raye-community`. The tag `raye-community/<version>` marks the commit a version was built from; older versions may have none.
Every published file is also in [package-files](https://github.com/Raye-Linux/package-files/releases).

- Where everything is: [the map of Raye's repositories](https://github.com/Raye-Linux)
- Send a change: [CONTRIBUTING.md](CONTRIBUTING.md)
- Ask a question: `#development` on [Discord](https://discord.gg/rayelinux)
- Report a bug: [an issue here](https://github.com/Raye-Linux/community/issues)

## License

GPL-3.0-or-later (`LICENSE`).

## Links

- Website: https://rayelinux.com
- Discord: https://discord.gg/rayelinux (questions, bug reports, news)
