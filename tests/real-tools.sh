#!/bin/bash
# Archives and database dumps from the real programs, whole and cut off. It starts database
# servers, so it is only for a machine that is thrown away afterwards.
set -euo pipefail
[ "${CI:-}" = true ] || { echo "only for a throwaway CI machine" >&2; exit 1; }
vb=$(realpath "$1")
cd "$(mktemp -d)"

mkdir -p "photos/2026 summer"
seq 1 200000 > photos/numbers.txt
head -c 3000000 /dev/urandom > "photos/2026 summer/größe.bin"
head -c 5000000 /dev/zero > photos/zeros.bin
: > photos/empty.txt
ln -s numbers.txt photos/link
ln photos/numbers.txt photos/hard.txt

tar cf gnu.tar photos
tar czf gnu.tar.gz photos
tar cJf gnu.tar.xz photos
tar cjf gnu.tar.bz2 photos
tar cf gnu.tar.zst --zstd photos
tar cf pax.tar.gz -z --format=pax photos
tar cf multi.tar.xz -I 'xz -T4 --block-size=1MiB' photos
tar cf long.tar.zst -I 'zstd -19 --long=27' photos
zip -qry info.zip photos
7z a -bd -snl lzma2.7z photos > /dev/null
7z a -bd -snl -ms=off ppmd.7z -m0=PPMd photos > /dev/null
7z a -bd -snl deflate64.zip -mm=Deflate64 photos > /dev/null
7z a -bd -snl lzma.zip -mm=LZMA photos > /dev/null
7z a -bd -snl bzip2.zip -mm=BZip2 photos > /dev/null

for archive in gnu.* pax.* multi.* long.* *.zip *.7z; do
  "$vb" test "$archive" > /dev/null || { "$vb" test "$archive"; echo "whole: $archive" >&2; exit 1; }
  "$vb" photos "$archive" > out.txt || { cat out.txt; echo "compare: $archive" >&2; exit 1; }
  grep -q '^MATCHES' out.txt
  # cut off in three places
  size=$(stat -c %s "$archive")
  for part in 10 50 99; do
    head -c $((size * part / 100)) "$archive" > "cut-$archive"
    code=0
    "$vb" test "cut-$archive" > out.txt || code=$?
    [ "$code" = 1 ] || { cat out.txt; echo "cut at $part %: $archive gave $code" >&2; exit 1; }
  done
  rm "cut-$archive"
  echo "ok $archive"
done

# encrypted: never fine, and never called broken
7z a -bd -psecret secret.7z photos > /dev/null
7z a -bd -psecret -mhe=on names.7z photos > /dev/null
7z a -bd -psecret secret.zip photos > /dev/null
for archive in secret.7z names.7z secret.zip; do
  code=0; "$vb" test "$archive" > out.txt || code=$?
  cat out.txt
  [ "$code" = 2 ]
  grep -q "it is encrypted" out.txt
done

sudo systemctl start mysql postgresql
export MYSQL_PWD=root
mysql -h 127.0.0.1 -uroot -e 'CREATE DATABASE vb; CREATE TABLE vb.t (n INT, s TEXT)'
seq 1 20000 | awk '{printf "INSERT INTO vb.t VALUES (%d, REPEAT(\"x\", 90));\n", $1}' > fill.sql
{ echo 'START TRANSACTION;'; cat fill.sql; echo 'COMMIT;'; } | mysql -h 127.0.0.1 -uroot
sudo -u postgres createdb vb
sudo -u postgres psql -q vb -c "CREATE TABLE t AS SELECT n, repeat('x', 90) s FROM generate_series(1, 20000) n"
mysqldump -h 127.0.0.1 -uroot vb > mysql.sql
sudo -u postgres pg_dump vb > postgres.sql
sudo -u postgres pg_dumpall > cluster.sql
for dump in mysql.sql postgres.sql cluster.sql; do
  "$vb" test "$dump" > /dev/null || { "$vb" test "$dump"; tail -5 "$dump"; exit 1; }
  # the connection broke, but gzip closed its file properly
  head -c $(($(stat -c %s "$dump") / 2)) "$dump" | gzip > "$dump.gz"
  gzip -t "$dump.gz"
  code=0; "$vb" test "$dump.gz" || code=$?
  [ "$code" = 1 ]
done
echo "all as expected"
