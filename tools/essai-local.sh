#!/bin/sh
# A real run on this machine: a throwaway PostgreSQL (account/tools/dev-db.sh),
# the account server and the community server on the loopback, two test
# accounts, then tools/essai_local.py. Nothing leaves 127.0.0.1.
#   essai-local.sh <account repo> <account binary> <community binary> <work dir>
set -eu
ACC_REPO=$1; ACC_BIN=$2; COM_BIN=$3; WORK=$4
here=$(cd "$(dirname "$0")" && pwd)
mkdir -p "$WORK/mail"; rm -f "$WORK"/mail/*
export RAYE_ACCOUNT_PG=${RAYE_ACCOUNT_PG:-$WORK/pg} RAYE_ACCOUNT_PG_PORT=${RAYE_ACCOUNT_PG_PORT:-55448}
admin=$(sh "$ACC_REPO/tools/dev-db.sh" start)
db() { echo "$admin" | sed "s#/account?#/$1?#"; }
for d in essai_account essai_community; do
  psql "$admin" -qc "DROP DATABASE IF EXISTS $d WITH (FORCE)" -c "CREATE DATABASE $d"
done
# A sendmail that files each letter under its recipient.
cat >"$WORK/sendmail" <<'SH'
#!/bin/sh
for a; do to=$a; done
cat >"$(dirname "$0")/mail/$(date +%s%N)-$to"
SH
chmod +x "$WORK/sendmail"
eval "$("$COM_BIN" keygen | sed 's/^/export /')"
RAYE_ACCOUNT_DATABASE_URL=$(db essai_account) RAYE_ACCOUNT_LISTEN=127.0.0.1:18787 \
RAYE_ACCOUNT_BASE_URL=http://127.0.0.1:18787 RAYE_ACCOUNT_SENDMAIL=$WORK/sendmail \
RAYE_ACCOUNT_COMMUNITY_URL=http://127.0.0.1:18790 RAYE_ACCOUNT_LOG=warn \
  "$ACC_BIN" >"$WORK/account.log" 2>&1 &
acc=$!
RAYE_COMMUNITY_DATABASE_URL=$(db essai_community) RAYE_COMMUNITY_LISTEN=127.0.0.1:18790 \
RAYE_COMMUNITY_BASE_URL=http://127.0.0.1:18790 RAYE_COMMUNITY_ACCOUNT_URL=http://127.0.0.1:18787 \
  "$COM_BIN" >"$WORK/community.log" 2>&1 &
com=$!
trap 'kill $acc $com 2>/dev/null; wait 2>/dev/null' EXIT
for i in $(seq 50); do
  curl -sf http://127.0.0.1:18787/healthz >/dev/null && curl -sf http://127.0.0.1:18790/healthz >/dev/null && break
  sleep 0.2
done
ESSAI_COMMUNITY_DB=$(db essai_community) python3 -I "$here/essai_local.py" \
  http://127.0.0.1:18787 http://127.0.0.1:18790 "$WORK/mail" --shot "$WORK/community.png"
