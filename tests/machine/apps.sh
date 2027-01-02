# Writes the files of the two apps that the runs use. Sourced after box.sh.
pg=mirror.gcr.io/library/postgres:18-alpine@$(json 'j["mirror.gcr.io/library/postgres:18-alpine"]' <refs.json)
nginx=mirror.gcr.io/library/nginx:1.28-alpine@$(json 'j["mirror.gcr.io/library/nginx:1.28-alpine"]' <refs.json)
# A database, and a writer that waits for it. It prints how many rows there are, once committed.
cat >ledger.toml <<T
name = "ledger"
title = "Ledger"
about = "A database with a writer."
memory = "384M"
disk = "512M"
[secrets]
database = { generate = 32 }
[services.db]
image = "$pg"
data = ["/var/lib/postgresql"]
ready = 5432
[services.db.env]
POSTGRES_PASSWORD = "{{secret.database}}"
[services.writer]
image = "$pg"
after = ["db"]
command = ["sh", "-c", "psql -qc 'create table if not exists t (n bigserial primary key)' || exit 1; while :; do psql -qtAc 'insert into t default values' -c \"select 'rows ' || count(*) from t\"; sleep 1; done"]
[services.writer.env]
PGHOST = "db"
PGUSER = "postgres"
PGPASSWORD = "{{secret.database}}"
T
# A web page over its data, with a line a second on disk and a secret that the owner typed.
cat >web.toml <<T
name = "web"
title = "Web"
about = "A test page."
memory = "128M"
disk = "1G"
[web]
port = 80
[secrets]
note = { about = "A note of the owner's" }
[services.web]
image = "$nginx"
command = ["sh", "-c", "[ -f /keep/blob ] || dd if=/dev/urandom of=/keep/blob bs=1M count=60; (while :; do echo . >>/keep/ticks; sync; echo ticks \$(wc -l </keep/ticks); sleep 1; done) & echo \"\$NOTE\" >/usr/share/nginx/html/note.txt; exec nginx -g 'daemon off;'"]
data = ["/keep"]
ready = 80
[services.web.env]
NOTE = "{{secret.note}}"
T
chmod 644 ledger.toml web.toml
note='{"note":"typed by the owner"}'
