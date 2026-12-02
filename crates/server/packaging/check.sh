#!/bin/sh
set -eu
cd "$(dirname "$0")/../../.."

version=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml)
arch=$(dpkg --print-architecture)
host=target/package/Detached-linux-amd64.deb
relay=target/relay-package/Detached-server-$version-linux-$arch.deb
archive=target/relay-package/Detached-server-$version-docker.tar.gz
image=detached-server:$version
domain=relay.test
unit=detached-server@$domain.service
dropin=/run/systemd/system/$unit.d
[ ! -e "$dropin" ]
[ ! -e /usr/bin/detached-server ]
[ ! -L /var/lib/detached-server ]
[ ! -e /var/lib/detached-server ]
work=$(mktemp -d /run/detached-relay-smoke.XXXXXX)
container=
volume=
installed=false
cleanup() {
  if [ -n "$container" ]; then docker rm -f "$container" >/dev/null; fi
  if [ -n "$volume" ]; then docker volume rm "$volume" >/dev/null; fi
  if $installed; then
    systemctl stop "$unit"
    systemctl clean --what=state "$unit"
    dpkg --remove detached-server
  fi
  rm -rf "$dropin" "$work"
  systemctl daemon-reload
}
trap cleanup EXIT

[ "$(dpkg-deb -f "$host" Package)" = detached ]
[ "$(dpkg-deb -f "$relay" Package)" = detached-server ]
for deb in "$host" "$relay"; do
  [ "$(dpkg-deb -f "$deb" Version)" = "$version" ]
  [ "$(dpkg-deb -f "$deb" Architecture)" = "$arch" ]
done
dpkg-deb -x "$host" "$work/host"
test -x "$work/host/usr/bin/detached"
test -x "$work/host/usr/bin/detached-cli"
cmp packaging/detached.service "$work/host/usr/lib/systemd/user/detached.service"
rule="$work/host/usr/share/doc/detached/detached-update.sudoers.example"
cmp packaging/detached-update.sudoers.example "$rule"
sed 's/^HOST_USER /nobody /' "$rule" > "$work/sudoers"
visudo -cf "$work/sudoers"

# Seed tokio-rustls-acme's DirCache so startup uses TLS without an ACME order.
directory=https://acme-v02.api.letsencrypt.org/directory
hash=$(printf '%s\0%s' "$domain" "$directory" | openssl dgst -sha256 -binary |
  openssl base64 -A | tr '/+' '_-' | tr -d '=')
cache=cached_cert_$hash
openssl req -x509 -newkey rsa:2048 -nodes -days 1 -subj "/CN=$domain" \
  -addext "subjectAltName=DNS:$domain" -keyout "$work/key" -out "$work/cert.pem"
openssl pkcs8 -topk8 -nocrypt -in "$work/key" > "$work/$cache"
cat "$work/cert.pem" >> "$work/$cache"
chmod 644 "$work/$cache"

probe() {
  port=$1
  shift
  identity=$("$@" curl --fail --silent --show-error --noproxy '*' --cacert "$work/cert.pem" \
    --resolve "$domain:$port:127.0.0.1" --max-time 2 --retry 10 --retry-delay 1 --retry-all-errors \
    "https://$domain:$port/v1/identity")
  printf '%s\n' "$identity" | jq -e '(.relay | length > 0) and (.fingerprint | length == 4)'
}

docker load --input "$archive"
[ "$(docker image inspect -f '{{index .Config.Labels "org.opencontainers.image.version"}}' "$image")" = "$version" ]
[ "$(docker run --rm "$image" --version)" = "detached-server $version" ]
volume=$(docker volume create)
docker run --rm --network none --entrypoint sh -v "$volume:/var/lib/detached-server" \
  --mount "type=bind,src=$work/$cache,dst=/relay-cert,readonly" "$image" -ec '
    install -d -m 0700 /var/lib/detached-server/acme
    install -m 0600 /relay-cert "/var/lib/detached-server/acme/$1"
  ' sh "$cache"
container=$(docker run -d --sysctl net.ipv4.ip_unprivileged_port_start=443 \
  -p 127.0.0.1::443 -v "$volume:/var/lib/detached-server" "$image" --domain "$domain")
address=$(docker port "$container" 443/tcp)
probe "${address##*:}"

dpkg --install "$relay"
installed=true
[ "$(/usr/bin/detached-server --version)" = "detached-server $version" ]
cmp crates/server/packaging/detached-server@.service "/usr/lib/systemd/system/detached-server@.service"
# ExecStartPre runs as the dynamic user, which cannot read systemd 249's credentials.
chmod 0644 "$work/$cache"
mkdir -p "$dropin"
cat > "$dropin/tls.conf" <<EOF
[Service]
PrivateNetwork=yes
BindReadOnlyPaths=$work/$cache:/run/relay-cert
ExecStartPre=/usr/bin/install -d -m 0700 /var/lib/detached-server/acme
ExecStartPre=/usr/bin/install -m 0600 /run/relay-cert /var/lib/detached-server/acme/$cache
EOF
systemctl daemon-reload
systemctl start "$unit" || { journalctl -u "$unit" --no-pager -n 60; exit 1; }
pid=$(systemctl show -p MainPID --value "$unit")
probe 443 nsenter --target "$pid" --net
