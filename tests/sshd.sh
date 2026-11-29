#!/bin/sh
# A private, user-mode OpenSSH server for the SSH tests (127.0.0.1:22422).
#
#   tests/sshd.sh start <dir>     create keys in <dir> and start the server
#   tests/sshd.sh stop <dir>
#
# Then:  TT_TEST_SSHD_DIR=<dir> cargo test ssh
#
# Only public key logins of the current user are accepted; password and
# keyboard-interactive logins cannot be tested without root (PAM).
set -eu
cmd=${1:?start or stop}
dir=${2:?directory for the keys}
case "$cmd" in
start)
    mkdir -p "$dir"
    dir=$(cd "$dir" && pwd)
    [ -f "$dir/host_key" ] || ssh-keygen -q -t ed25519 -N '' -f "$dir/host_key"
    [ -f "$dir/client_key" ] || ssh-keygen -q -t ed25519 -N '' -f "$dir/client_key"
    # a passphrase protected RSA key for the passphrase prompt test
    [ -f "$dir/client_rsa" ] || ssh-keygen -q -t rsa -b 3072 -N 'secret pass' -f "$dir/client_rsa"
    cat "$dir/client_key.pub" "$dir/client_rsa.pub" > "$dir/authorized_keys"
    chmod 600 "$dir/authorized_keys" "$dir/host_key" "$dir/client_key" "$dir/client_rsa"
    cat > "$dir/sshd_config" <<CFG
Port 22422
ListenAddress 127.0.0.1
HostKey $dir/host_key
PidFile $dir/sshd.pid
AuthorizedKeysFile $dir/authorized_keys
PasswordAuthentication no
KbdInteractiveAuthentication no
PubkeyAuthentication yes
UsePAM no
StrictModes no
AllowTcpForwarding yes
X11Forwarding yes
Subsystem sftp internal-sftp
CFG
    sshd=$(command -v sshd || echo /usr/sbin/sshd)
    "$sshd" -f "$dir/sshd_config" -E "$dir/sshd.log"
    echo "sshd listening on 127.0.0.1:22422 (TT_TEST_SSHD_DIR=$dir)"
    ;;
stop)
    if [ -f "$dir/sshd.pid" ]; then kill "$(cat "$dir/sshd.pid")"; fi
    ;;
*)
    echo "usage: $0 start|stop <dir>" >&2
    exit 2
    ;;
esac
