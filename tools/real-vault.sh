#!/bin/bash
# Development helper (Linux): checks the company's Vault support against the real HashiCorp Vault
# and a real OpenSSH server. Both are temporary, listen on this computer only and end with the test.
#   bash tools/real-vault.sh <folder with an unpacked openssh-server> [cargo test options]
# It never uses this computer's own Vault settings, tokens or SSH server.
set -e
ssh_root=$(realpath "$1"); shift
work=$(mktemp -d /tmp/mao-vault-XXXXXX)
real_home=$HOME
me=$(id -un)
for v in $(env | grep -o '^VAULT_[A-Z_]*' || true); do unset "$v"; done
stop() { kill $vault_pid $sshd_pid 2>/dev/null || true; }
trap stop EXIT

mkdir -p "$work/home" "$work/tls"
HOME=$work/home timeout 300 vault server -dev -dev-tls -dev-tls-cert-dir="$work/tls" -dev-no-store-token \
  -dev-root-token-id=raiz -dev-listen-address=127.0.0.1:8299 > "$work/vault.log" 2>&1 &
vault_pid=$!
v() { HOME=$work/home VAULT_ADDR=https://127.0.0.1:8299 VAULT_CACERT=$work/tls/vault-ca.pem VAULT_TOKEN=raiz vault "$@"; }
for _ in $(seq 50); do v status > /dev/null 2>&1 && break; sleep 0.2; done
v version

# What the administrator's guide (VAULT.md) tells to do.
v secrets enable -path=ssh-client-signer ssh
v write -field=public_key ssh-client-signer/config/ca generate_signing_key=true > "$work/ca.pub"
role() {
  printf '{"key_type":"ca","allow_user_certificates":true,"allowed_users":"%s","allowed_extensions":"permit-pty","default_extensions":{"permit-pty":""},"ttl":"5m","max_ttl":"10m"}' "$me"
}
role | v write ssh-client-signer/roles/mao-sshclient -
role | v write ssh-client-signer/roles/curta -
v policy write mao-sshclient - <<'EOF'
path "secret/metadata/mao-sshclient" { capabilities = ["list"] }
path "secret/metadata/mao-sshclient/*" { capabilities = ["list"] }
path "secret/data/mao-sshclient/*" { capabilities = ["read"] }
path "secret/data/mao-sshclient/proibido" { capabilities = ["deny"] }
path "ssh-client-signer/sign/mao-sshclient" { capabilities = ["update"] }
path "antigo/servidores/*" { capabilities = ["read", "list"] }
path "antigo/servidores" { capabilities = ["list"] }
EOF
v auth enable userpass
v write auth/userpass/users/ana password=senha-da-ana token_policies=mao-sshclient token_ttl=1h
v kv put secret/mao-sshclient/web host=127.0.0.1 port=2299 user="$me"
v kv put secret/mao-sshclient/Produção/banco host=10.0.0.9 user=raiz
v kv put secret/mao-sshclient/proibido host=10.0.0.10
v secrets enable -path=antigo -version=1 kv
v kv put antigo/servidores/web host=127.0.0.1 port=2299 user="$me"

ssh-keygen -q -t ed25519 -N '' -f "$work/host_key"
cat > "$work/sshd_config" <<EOF
Port 2299
ListenAddress 127.0.0.1
HostKey $work/host_key
PidFile $work/sshd.pid
TrustedUserCAKeys $work/ca.pub
AuthorizedKeysFile none
PasswordAuthentication no
KbdInteractiveAuthentication no
UsePAM no
StrictModes no
LogLevel VERBOSE
SshdSessionPath $ssh_root/usr/lib/openssh/sshd-session
SshdAuthPath $ssh_root/usr/lib/openssh/sshd-auth
Subsystem sftp internal-sftp
EOF
LD_LIBRARY_PATH=$ssh_root/usr/lib/x86_64-linux-gnu timeout 300 "$ssh_root/usr/sbin/sshd" -D -e -f "$work/sshd_config" > "$work/sshd.log" 2>&1 &
sshd_pid=$!
sleep 1

status=0
HOME=$real_home TEST_VAULT=https://127.0.0.1:8299 TEST_CA=$work/tls/vault-ca.pem TEST_USER=$me \
  timeout 280 cargo test --locked --test company "$@" -- --ignored --nocapture || status=$?
echo "---- the SSH server saw:"
grep -E "Accepted|Certificate|rror|ailed" "$work/sshd.log" | tail -12 || tail -20 "$work/sshd.log"
exit $status
