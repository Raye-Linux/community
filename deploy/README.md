# Putting Raye Community online

Nothing here is applied anywhere yet. What it takes:

1. **A machine.** A small VM is enough (1 vCPU, 1 GB, 8 GB disk): the
   server is one binary, about 4 MB in release, and keeps everything in
   PostgreSQL. PostgreSQL 17 on the same VM, or a database on an existing
   server reached over its Unix socket or the LAN.
2. **The database.** `setup-db.sql` as postgres, then (local socket)
   `local raye_community raye_community peer` in `pg_hba.conf`.
3. **The key pair.** `raye-community keygen` prints two lines:
   `RAYE_COMMUNITY_TICKET_PUBKEY` goes in this server's env,
   `RAYE_ACCOUNT_COMMUNITY_KEY` goes in the account server's env with
   `RAYE_ACCOUNT_COMMUNITY_URL=https://community.rayelinux.com`, then the
   account server is restarted. Until both are set, the account site answers
   404 on `/account/community/ticket` and nobody can sign in.
4. **The server.** `cargo build --release --locked`, copy
   `target/release/raye-community` to `/usr/local/bin/`,
   `useradd --system --no-create-home raye-community`,
   `server.env.example` to `/etc/raye-community/server.env` (0600), filled
   in, `raye-community.service` to `/etc/systemd/system/`, then
   `systemctl enable --now raye-community`. Check:
   `curl -s http://127.0.0.1:8790/healthz` answers `ok`.
5. **The front.** `nginx-community.conf` on the reverse proxy with BACKEND
   replaced, a firewall rule that lets only the proxy reach port 8790, and
   the public name: in the lab, a rule `community.rayelinux.com` in the
   Cloudflare tunnel to nginx and a proxied CNAME to the tunnel. WebSockets
   pass through the tunnel as they are.
6. **Staff.** Roles come from the Raye account, in the sign-in ticket: staff
   is given on the account server (`raye-account-server role set <email>
   staff`), moderators from its admin panel, and Raye Community takes the
   role at each sign-in. `RAYE_COMMUNITY_STAFF` is only read for tickets of
   an account server older than roles; leave it empty once both are updated.
   Display ordering and deduplication of roles and badges are documented in
   `docs/roles.md`.
7. **Backups.** Messages, reports and the moderation log live only in this
   database: add it to the nightly database dump.

The desktop window (`app/`, package `raye-community`) opens
`https://community.rayelinux.com` and `https://account.rayelinux.com`; for
another address, start it with `-- --url=<community> --account=<account>`.
