#!/bin/bash
#
# Set up a Fedora dev VM for working on multibox's Linux support from a
# multibox sandbox (docs/development/developing-in-a-sandbox.md).
#
# Run as the VM's 'mbox' user, in a VM created with something like:
#
#   mbox vm create -i fedora-45 --nested --memory 8G --cpus 4 \
#       --disk-size 40G --attach-image fedora-45 dev
#
# It can be run again; it only changes what isn't set up yet. (It doesn't
# upgrade OpenShell; dnf can do that, given newer RPMs.)
#
#   MBOX              the mbox binary to configure (default: 'mbox' on PATH,
#                     else ~/multibox/target/debug/mbox); the multibox steps
#                     are skipped if there's none
#   OPENSHELL_RPMS    a directory with the openshell and openshell-gateway
#                     RPMs to install. A sandbox's VMs can't reach github.com,
#                     so download them in the sandbox and copy them in (see
#                     docs/development/developing-in-a-sandbox.md). Without
#                     it, the latest release's are downloaded from GitHub
#                     (which works in a VM created on the host).

set -euo pipefail

CREDENTIALS=/run/credentials/@system
ARCH=$(uname -m)

step() {
    echo "==> $*" >&2
}

die() {
    echo "vm-setup: $*" >&2
    exit 1
}

[ "$(id -un)" = mbox ] || die "run this as the VM's 'mbox' user"
# Read the guest’s OS metadata at runtime.
# shellcheck source=/dev/null
. /etc/os-release
[ "$ID" = fedora ] || die "this is for Fedora VMs (this is $PRETTY_NAME)"

# --- nested virtualization ---

step "Checking /dev/kvm"
if ! [ -c /dev/kvm ]; then
    die "/dev/kvm is missing; create the VM with --nested (on a host that supports it)"
fi
[ -r /dev/kvm ] && [ -w /dev/kvm ] || die "/dev/kvm isn't usable by $(id -un)"

# --- packages ---

case "$ARCH" in
    aarch64) QEMU=qemu-system-aarch64-core EDK2=edk2-aarch64 ;;
    x86_64) QEMU=qemu-system-x86-core EDK2=edk2-ovmf ;;
    *) die "unsupported architecture $ARCH" ;;
esac
packages=("$QEMU" "$EDK2" qemu-img gvisor-tap-vsock xorriso rsync)
missing=()
for p in "${packages[@]}"; do
    rpm -q "$p" >/dev/null 2>&1 || missing+=("$p")
done
if [ ${#missing[@]} -gt 0 ]; then
    step "Installing ${missing[*]}"
    sudo dnf -y -q install "${missing[@]}"
fi

# --- OpenShell ---

# The RPMs are only built for one Fedora release, but they're static enough.
if ! rpm -q openshell-gateway >/dev/null 2>&1; then
    if [ -n "${OPENSHELL_RPMS:-}" ]; then
        step "Installing OpenShell from $OPENSHELL_RPMS"
        sources=()
        for name in openshell openshell-gateway; do
            found=("$OPENSHELL_RPMS/$name"-[0-9]*."$ARCH".rpm)
            [ -e "${found[0]}" ] || die "no $name-*.$ARCH.rpm in $OPENSHELL_RPMS"
            sources+=("${found[0]}")
        done
    else
        step "Installing the latest OpenShell release from GitHub"
        mapfile -t sources < <(
            curl -fsSL https://api.github.com/repos/ai-openshell/openshell/releases/latest |
                grep -o '"browser_download_url": *"[^"]*"' | grep -o 'https://[^"]*' |
                grep -E "/openshell(-gateway)?-[0-9][^/]*\.$ARCH\.rpm\$")
        [ ${#sources[@]} -eq 2 ] || die "can't find OpenShell's RPMs for $ARCH on GitHub"
    fi
    sudo dnf -y -q install "${sources[@]}"
fi

# The gateway is a user service, and must keep running without a login.
if [ "$(loginctl show-user mbox --property=Linger --value 2>/dev/null)" != yes ]; then
    step "Enabling lingering for mbox"
    sudo loginctl enable-linger mbox
fi
if ! systemctl --user is-active --quiet podman.socket; then
    step "Starting podman.socket"
    systemctl --user enable --now podman.socket
fi
if ! systemctl --user is-active --quiet openshell-gateway; then
    step "Starting the OpenShell gateway"
    systemctl --user enable --now openshell-gateway
fi
gateway_connected() {
    # 'openshell status' succeeds even with no gateway.
    openshell status 2>&1 | grep -q 'Status: Connected'
}
if ! gateway_connected; then
    step "Registering the gateway with the OpenShell CLI"
    # The gateway generates its certificates as it starts.
    for _ in $(seq 30); do
        [ -d "$HOME/.config/openshell/gateways/openshell/mtls" ] && break
        sleep 1
    done
    openshell gateway add --local https://127.0.0.1:17670
    # The certificates come before the gateway is listening.
    for _ in $(seq 30); do
        gateway_connected && break
        sleep 1
    done
    gateway_connected || die "the OpenShell gateway isn't answering; see: journalctl --user -u openshell-gateway"
fi

# --- ssh, for the inner multibox's VMs ---

if ! [ -f "$HOME/.ssh/id_ed25519" ]; then
    step "Generating an ssh key"
    ssh-keygen -q -t ed25519 -N '' -f "$HOME/.ssh/id_ed25519"
fi
if ! grep -qs 'Host \*\.mbox\.test' "$HOME/.ssh/config"; then
    step "Adding *.mbox.test to ~/.ssh/config"
    cat >>"$HOME/.ssh/config" <<'EOF'
Host *.mbox.test
  User mbox
  ProxyCommand mbox vm ssh-proxy %h %p
  StrictHostKeyChecking no
  UserKnownHostsFile /dev/null
EOF
    chmod 600 "$HOME/.ssh/config"
fi

# --- attached images ---

# Each attached image is described by a credential (see src/vm/attach.rs).
# Both those and the devices are root's; give mbox read access to the
# devices, now and at every boot. The device names are stable for a VM.
attached=()
if sudo test -d "$CREDENTIALS"; then
    mapfile -t attached < <(sudo find "$CREDENTIALS" -maxdepth 1 -name 'mbox.image.*' | sort)
fi
if [ ${#attached[@]} -gt 0 ]; then
    rules=/etc/udev/rules.d/90-mbox-attached.rules
    new_rules=$(mktemp)
    echo "# Attached images, for multibox (written by dev/vm-setup.sh)" >"$new_rules"
    for cred in "${attached[@]}"; do
        device=$(sudo cat "$cred" | tr ' ' '\n' | sed -n 's/^device=//p')
        [ -n "$device" ] || die "no device in $cred"
        real=$(readlink -f "$device")
        echo "KERNEL==\"$(basename "$real")\", OWNER=\"mbox\", MODE=\"0440\"" >>"$new_rules"
    done
    if ! sudo cmp -s "$new_rules" "$rules"; then
        step "Giving mbox access to attached images"
        sudo install -m 0644 "$new_rules" "$rules"
        sudo udevadm control --reload
        sudo udevadm trigger --subsystem-match=block --settle
    fi
    rm -f "$new_rules"
fi

# --- the inner multibox ---

if [ -z "${MBOX:-}" ]; then
    if command -v mbox >/dev/null; then
        MBOX=mbox
    elif [ -x "$HOME/multibox/target/debug/mbox" ]; then
        MBOX=$HOME/multibox/target/debug/mbox
    fi
fi
if [ -z "${MBOX:-}" ]; then
    step "No mbox binary yet; copy one in and run this again to configure it"
    exit 0
fi
# The ssh ProxyCommand uses 'mbox' from PATH.
if ! command -v mbox >/dev/null; then
    step "Linking $MBOX as ~/.local/bin/mbox"
    mkdir -p "$HOME/.local/bin"
    ln -sf "$(readlink -f "$MBOX")" "$HOME/.local/bin/mbox"
fi

# The same mirror as this VM, from the repo file cloud-init wrote.
mirror=$(sed -n 's|^baseurl=\(.*\)/releases/.*|\1|p' /etc/yum.repos.d/fedora.repo 2>/dev/null || true)
if [ -n "$mirror" ] && [ "$("$MBOX" config get fedora.mirror 2>/dev/null)" != "$mirror" ]; then
    step "Setting fedora.mirror to $mirror"
    "$MBOX" config set fedora.mirror "$mirror"
fi

if [ ${#attached[@]} -gt 0 ]; then
    copies=$(mktemp -d)
    trap 'rm -rf "$copies"' EXIT
    for cred in "${attached[@]}"; do
        # Written as mbox, on purpose.
        # shellcheck disable=SC2024
        sudo cat "$cred" >"$copies/$(basename "$cred")"
    done
    step "Importing attached images"
    "$MBOX" vmimage import-attached --credentials "$copies"
fi

step "Done. Start the daemon with: $MBOX daemon run"
