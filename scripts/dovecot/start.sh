#!/usr/bin/env bash
# Starts two Dovecot servers for crates/sync/tests/dovecot.rs, over the same mail, with a certificate made here.
# Port 10993 is Dovecot as it comes, and 10143 the same without TLS. Port 10994 offers neither CONDSTORE nor QRESYNC.
# Also mounts a file system of 24 MB at DIR/small, for the test of a full disk. Use: start.sh DIR
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
dir=$1
mkdir -p "$dir/mail" "$dir/small"
cd "$dir"

# A certificate authority of its own, because a certificate that is one cannot also be the server's.
key=(-newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes)
openssl req -x509 "${key[@]}" -days 2 -subj "/CN=Made-up test authority" -keyout ca.key -out ca.pem
openssl req -new "${key[@]}" -subj "/CN=127.0.0.1" -keyout key.pem -out server.csr
printf '%s\n' 'basicConstraints=CA:FALSE' 'subjectAltName=IP:127.0.0.1' 'extendedKeyUsage=serverAuth' > server.ext
openssl x509 -req -in server.csr -CA ca.pem -CAkey ca.key -CAcreateserial -days 2 -extfile server.ext -out cert.pem
openssl x509 -in ca.pem -outform der -out ca.der

# One user for each test.
for user in first with-qresync without-qresync cut renumbered full killed two-a two-b watch unreadable; do
  echo "$user:made-up-password"
done > users

# start NAME TLS_PORT PLAIN_PORT
start() {
  mkdir -p "run-$1" "state-$1"
  sed -e "s|@DIR@|$dir|g" -e "s|@NAME@|$1|g" -e "s|@PORT@|$2|g" -e "s|@PLAIN@|$3|g" \
    -e "s|@USER@|$(id -un)|g" -e "s|@GROUP@|$(id -gn)|g" -e "s|@UID@|$(id -u)|g" -e "s|@GID@|$(id -g)|g" \
    "$here/dovecot.conf" > "$1.conf"
  if [ "$1" = basic ]; then
    printf '%s\n' 'protocol imap {' '  imap_capability = IMAP4rev1 SASL-IR LOGIN-REFERRALS ID ENABLE IDLE LITERAL+' \
      '}' >> "$1.conf"
  fi
  /usr/sbin/dovecot -c "$dir/$1.conf"
}
start full 10993 10143
start basic 10994 0

sudo mount -t tmpfs -o "size=24m,uid=$(id -u),gid=$(id -g),mode=700" tmpfs "$dir/small"
