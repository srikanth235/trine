#!/bin/sh
# Installs Trine on this box: checks that it can run here, downloads the package of the newest
# release, checks it against the release's checksums, installs it and prints the link to set it up.
#
#   curl -fsSL https://github.com/srikanth235/trine/releases/latest/download/install.sh | sudo sh
#   sudo sh install.sh build/packages/trine-amd64.deb    # a package you built yourself
#
# On another computer, whose agents should reach the server, it only puts the `trine` program in
# ~/.local/bin, for the user who runs it, and runs it with what follows:
#
#   curl -fsSL https://github.com/srikanth235/trine/releases/latest/download/install.sh | sh -s -- join CODE
#   curl -fsSL … | sh -s -- connect-agents    # in the setup script of a cloud environment
#
# TRINE_VERSION=v0.1.0 picks a release other than the newest, and TRINE_FROM=URL another place that has
# the same files, such as file:///home/ana/trine/build/packages.
set -eu
repository=https://github.com/srikanth235/trine

die() {
    printf '%s\n' "$*" >&2
    exit 1
}

# Gets `file` into the folder `work`, as it was released.
download() {
    command -v curl >/dev/null || die "Install curl first."
    if [ -n "${TRINE_FROM:-}" ]; then
        from=$TRINE_FROM
    elif [ -n "${TRINE_VERSION:-}" ]; then
        from=$repository/releases/download/$TRINE_VERSION
    else
        from=$repository/releases/latest/download
    fi
    curl -fsSL -o "$work/SHA256SUMS" "$from/SHA256SUMS" ||
        die "Couldn't download from $from.
Trine may have no published release yet. Then build it yourself:
  git clone $repository && cd trine
See CONTRIBUTING.md there."
    curl -fL --progress-bar -o "$work/$file" "$from/$file" || die "Couldn't download $from/$file."
    sums=sha256sum
    command -v sha256sum >/dev/null || sums="shasum -a 256"
    (cd "$work" && grep " $file\$" SHA256SUMS | $sums -c - >/dev/null) ||
        die "The download doesn't match the release's checksum. Nothing was installed. Try again."
}
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

# What this is on another computer than the server.
elsewhere() {
    [ -z "${SUDO_USER:-}" ] || die "Run this without sudo, as the user your agents run as."
    # On the server itself, the program knows what to say.
    if [ -e /usr/lib/trine/trine-runner ] || [ -e /usr/local/lib/trine/trine-runner ]; then
        trine "$@" </dev/null
        return
    fi
    case $(uname -s) in
        Linux) file=trine-linux-$(uname -m) ;;
        Darwin) file=trine-macos-$(uname -m) ;;
        *) die "Trine's program runs on Linux and on a Mac. This is $(uname -s)." ;;
    esac
    case $file in
        trine-linux-x86_64 | trine-linux-aarch64 | trine-macos-arm64) ;;
        *) die "There is no program for this kind of computer: ${file#trine-}." ;;
    esac
    download
    bin=$HOME/.local/bin
    mkdir -p "$bin"
    chmod 755 "$work/$file"
    # One that runs can't be written over, only replaced.
    cp "$work/$file" "$bin/trine.new"
    mv "$bin/trine.new" "$bin/trine"
    case :$PATH: in
        *":$bin:"*) echo "\`trine\` is in $bin." ;;
        *) echo "\`trine\` is in $bin. To type it without that, add the folder to your PATH." ;;
    esac
    "$bin/trine" "$@" </dev/null
}
case ${1:-} in
    join | connect-agents)
        elsewhere "$@"
        exit
        ;;
esac

[ "$(id -u)" = 0 ] || die "Run this as root, with sudo."

# Each says that Trine can run here, or why not, and which `file` it needs.
check_mac() {
    file=trine-macos-arm64.tar.gz
    # A program for Intel's Macs is told that this is one of those.
    [ "$(sysctl -n hw.optional.arm64 2>/dev/null)" = 1 ] ||
        die "Trine needs a Mac with Apple silicon, an M1 or newer."
    release=$(sw_vers -productVersion)
    [ "${release%%.*}" -ge 15 ] || die "Trine needs macOS 15 or newer. This is $release."
    [ "$(sysctl -n kern.hv_support)" = 1 ] ||
        die "This Mac can't run virtual machines, so no apps could run. If it is one itself, use the
Mac it runs on."
}
check_linux() {
    machine=$(uname -m)
    case $machine in
        x86_64) arch=amd64 ;;
        aarch64) arch=arm64 ;;
        armv*) die "This is a 32-bit system. Trine needs a 64-bit one. A Raspberry Pi 4 or newer can run it:
put Raspberry Pi OS (64-bit) on it." ;;
        *) die "Trine needs a 64-bit Intel, AMD or ARM machine. This one is $machine." ;;
    esac
    # The 32-bit Raspberry Pi OS runs on a 64-bit kernel.
    [ "$(getconf LONG_BIT)" = 64 ] ||
        die "This is a 32-bit system on a 64-bit machine. Trine needs the 64-bit one, such as
Raspberry Pi OS (64-bit)."
    [ -d /run/systemd/system ] ||
        die "Trine needs a Linux system run by systemd. Containers, and WSL without systemd, won't do."
    if command -v apt-get >/dev/null; then
        file=trine-$arch.deb
    elif command -v dnf >/dev/null; then
        file=trine-$machine.rpm
    else
        die "Trine has packages for Debian 12+, Ubuntu 22.04+ and Fedora. This system has neither apt nor dnf."
    fi
    systemd=$(systemctl --version | sed -n '1s/^systemd \([0-9]*\).*/\1/p')
    [ "$systemd" -ge 249 ] ||
        die "This system is too old. Trine needs Debian 12+, Ubuntu 22.04+ or a current Fedora."

    # Apps run in virtual machines, so the processor has to be able to make them.
    if [ ! -e /dev/kvm ]; then
        modprobe kvm_intel 2>/dev/null || modprobe kvm_amd 2>/dev/null || :
    fi
    if [ ! -e /dev/kvm ]; then
        if [ "$machine" = aarch64 ]; then
            die "This system has no /dev/kvm, so no apps could run. Raspberry Pi OS (64-bit) has it on a Pi 4 or
newer. Rented ARM servers mostly don't, unless they are bare metal."
        elif grep -qwE 'vmx|svm' /proc/cpuinfo; then
            die "The processor can virtualise, but /dev/kvm is missing. See 'sudo dmesg | grep -i kvm'.
If it says disabled by BIOS, turn on Intel VT-x or AMD SVM in the BIOS settings."
        elif grep -qw hypervisor /proc/cpuinfo; then
            die "This is a virtual machine without nested virtualisation, so no apps could run.
On your own hypervisor, turn on nested virtualisation for this VM. Many rented servers (VPS)
don't offer it: use one that does, or real hardware."
        else
            die "Turn on Intel VT-x or AMD SVM in the BIOS settings. Without it no apps can run."
        fi
    fi
}
case $(uname -s) in
    Darwin) check_mac ;;
    Linux) check_linux ;;
    *) die "Trine runs on Linux and on a Mac. This is $(uname -s)." ;;
esac

# apt reads packages as a user of its own.
chmod 755 "$work"
if [ $# -gt 0 ]; then
    [ -f "$1" ] || die "There is no file $1."
    package=$(realpath "$1")
else
    download
    package=$work/$file
fi

before=
if [ -f /var/lib/trine/trine.db ] || [ -f /var/db/trine/trine.db ]; then before=yes; fi
if [ "$(uname -s)" = Darwin ]; then
    tar -xzf "$package" -C "$work"
    "$work/trine/install"
elif command -v apt-get >/dev/null; then
    apt-get update -q || echo "Couldn't refresh the package lists. Trying with the ones there are." >&2
    apt-get install -y "$package"
else
    dnf install -y "$package"
fi

# The services need a moment before they answer.
for _ in 1 2 3 4 5 6 7 8 9 10; do
    if trine doctor >/dev/null 2>&1; then break; fi
    sleep 1
done
echo
echo "Checking this box:"
trine doctor | grep -v '^ok ' || :
echo
if [ -n "$before" ]; then
    echo "Trine is installed again, with your apps and settings as they were."
    echo "If you forgot the password, or never set one: sudo trine setup-code"
else
    trine setup-code
fi
if [ -z "$before" ]; then
    echo
    echo "To use it from another computer, run \`trine set-up\` here and then \`trine pair laptop --owner\`."
    echo "That says what to do there."
fi
