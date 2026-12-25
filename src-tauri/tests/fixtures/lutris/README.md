# Lutris fixture

`pga.db` reproduces the schema of a real Lutris 0.5.23 library (`~/.local/share/lutris/pga.db`
on the couch box, read-only copy). Rows are a few real game titles plus synthetic edge cases;
install paths and timestamps are placeholders, no personal data.

| id | case |
|----|------|
| 5, 6 | `wine` runner, installed (5 is also in a normal category) |
| 11 | `linux` runner, installed |
| 12 | `installed = 0` — skipped |
| 13 | in Lutris's `.hidden` category — skipped |
| 14 | `runner = steam` — skipped (Steam importer covers it) |
| 15 | `service = steam` — skipped |
| 16 | NULL name — skipped |

Regenerate after editing `pga.sql`: `rm pga.db && sqlite3 pga.db < pga.sql`.
