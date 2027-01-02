#!/bin/sh
# Installs Trine on this box: checks that it can run here, downloads the package of the newest
# release, checks it against the release's checksums, installs it, and has you choose a password and connect your phone.
#
#   curl -fsSL https://github.com/srikanth235/trine/releases/latest/download/install.sh | sudo sh
#   sudo sh install.sh build/packages/trine-amd64.deb    # a package you built yourself
#
# On another computer, whose agents should reach the server, it only puts the `trine` program in
# ~/.local/bin, for the user who runs it, and runs it with what follows. The computer behind a chat in the
# Claude, ChatGPT or Grok app is one too:
#
#   curl -fsSL https://github.com/srikanth235/trine/releases/latest/download/install.sh | sh -s -- join CODE
#   curl -fsSL … | sh -s -- join CODE --as claude
#   curl -fsSL … | sh -s -- connect-agents    # in the setup script of a cloud environment
#
# To try Trine out, where an agent installs it and nobody has a terminal, such as in a cloud session. It asks for no
# password and shows the code for the owner's first device. And to take Trine off this machine again, with --all for
# the apps' data too:
#
#   curl -fsSL … | sudo sh -s -- try
#   curl -fsSL … | sudo sh -s -- remove --all
#
# TRINE_VERSION=v0.1.0 picks a release other than the newest, and TRINE_FROM=URL another place that has
# the same files, such as file:///home/ana/trine/build/packages.
set -eu
repository=https://github.com/srikanth235/trine
standalone=
supervisor=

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
    # Root's shell doesn't look there, and is all there is behind some chats.
    [ "$(id -u)" != 0 ] || bin=/usr/local/bin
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

# The apps' data stays, unless it is asked to go.
remove() {
    case ${1:-} in
        "" | --all) ;;
        *) die "Say \`remove\`, or \`remove --all\` to delete the apps' data too." ;;
    esac
    if [ "$(uname -s)" = Darwin ]; then
        [ -x /usr/local/lib/trine/uninstall ] || die "Trine isn't installed here."
        /usr/local/lib/trine/uninstall "$@"
        return
    fi
    data=/var/lib/trine
    if [ -f /etc/trine/standalone-data ]; then
        data=$(cat /etc/trine/standalone-data)
        case $data in /?*) ;; *) die "/etc/trine/standalone-data doesn't say where the apps' data is." ;; esac
        unit=/etc/systemd/system/trine-standalone.service
        if [ -d /run/systemd/system ] && [ -f "$unit" ]; then
            systemctl disable --now trine-standalone.service
        fi
        if [ -x /usr/local/bin/trine ]; then
            # Apps outlive the server, and what still runs has its files open.
            TRINE_DATA_DIR=$data TRINE_STANDALONE=1 TRINE_ISOLATION=$(cat /etc/trine/standalone-runtime) \
                /usr/local/bin/trine serve --stop --apps || die "Something of Trine still runs, so nothing was deleted."
        fi
        rm -f "$unit" /usr/local/bin/trine /var/log/trine-serve.log
        rm -rf /usr/local/lib/trine /usr/local/share/trine
        [ ! -d /run/systemd/system ] || systemctl daemon-reload
    elif command -v dpkg >/dev/null && dpkg -s trine >/dev/null 2>&1; then
        if [ -n "${1:-}" ]; then apt-get purge -y trine; else apt-get remove -y trine; fi </dev/null
    elif command -v rpm >/dev/null && rpm -q trine >/dev/null 2>&1; then
        dnf remove -y trine </dev/null
    elif [ ! -d "$data" ]; then
        die "Trine isn't installed here."
    fi
    if [ -z "${1:-}" ]; then
        echo "Trine is gone. The apps' data is still in $data. Install Trine again, and it goes on with them."
        return
    fi
    if grep -qF " $data/" /proc/mounts; then
        die "A disk of Trine is still in use, so the data in $data was not deleted. Restart this machine, then run this again."
    fi
    rm -rf --one-file-system "$data" "$data-door" "$data-web" /run/trine /etc/trine
    for user in trine-web trine-proxy trine-door; do
        userdel "$user" 2>/dev/null || :
    done
    echo "Trine and all its data are gone. Backups on a drive or somewhere else are still there."
}
try=
case ${1:-} in
    remove)
        shift
        remove "$@"
        exit
        ;;
    try)
        shift
        try=yes
        ;;
esac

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
    boot=
    if [ -d /run/systemd/system ] && [ "$(cat /proc/1/comm)" = systemd ]; then
        boot=systemd
    fi
    if command -v apt-get >/dev/null; then
        file=trine-$arch.deb
    elif command -v dnf >/dev/null; then
        file=trine-$machine.rpm
    else
        die "Trine has packages for Debian 12+, Ubuntu 22.04+ and Fedora. This system has neither apt nor dnf."
    fi

    standalone=${TRINE_STANDALONE:-}
    runtime=${TRINE_ISOLATION:-auto}
    if [ -f /etc/trine/standalone-data ]; then
        standalone=yes
        if [ -z "${TRINE_ISOLATION:-}" ] && [ -f /etc/trine/standalone-runtime ]; then
            runtime=$(cat /etc/trine/standalone-runtime)
        fi
    fi
    [ -n "$boot" ] || standalone=yes
    case $runtime in
        kvm | auto)
            if [ ! -e /dev/kvm ]; then
                modprobe kvm_intel 2>/dev/null || modprobe kvm_amd 2>/dev/null || :
            fi
            if [ -c /dev/kvm ]; then
                runtime=kvm
            elif [ "$runtime" = kvm ]; then
                die "TRINE_ISOLATION=kvm needs /dev/kvm."
            elif ! command -v podman >/dev/null && command -v docker >/dev/null &&
                command -v dockerd >/dev/null && command -v containerd >/dev/null; then
                runtime=docker
            else
                runtime=podman
            fi ;;
        docker | podman) ;;
        *) die "Use TRINE_ISOLATION=auto, kvm, podman or docker." ;;
    esac
    # The packaged VM engine cannot enter namespaces or run a container daemon.
    [ "$runtime" = kvm ] || standalone=yes
    if [ -z "$standalone" ]; then
        systemd=$(systemctl --version | sed -n '1s/^systemd \([0-9]*\).*/\1/p')
        [ "$systemd" -ge 249 ] ||
            die "This system is too old. Trine needs Debian 12+, Ubuntu 22.04+ or a current Fedora."
        return
    fi
    [ "$runtime" != kvm ] || die "Linux KVM needs Trine's packaged systemd sandbox. For a standalone install select TRINE_ISOLATION=podman or docker explicitly."
    if [ -e /usr/lib/trine/trine-runner ] || [ -e /usr/lib/systemd/system/trine-engine.service ]; then
        die "A packaged server is installed. Keep its configuration and data separate from a standalone installation."
    fi
    if [ -f /etc/trine/standalone-runtime ] && [ "$runtime" != "$(cat /etc/trine/standalone-runtime)" ]; then
        die "Keep the installed runtime. A different daemon cannot stop the existing app processes."
    fi
    echo "Apps will use a private $runtime image store and share the host kernel. Each app gets a disk limit for its kept folders."
    if [ "$runtime" = podman ] && ! command -v podman >/dev/null; then
        if command -v apt-get >/dev/null; then
            apt-get update -q || :
            apt-get install -y podman
        else
            dnf install -y podman
        fi
    fi
    # Probing the caller's default runtime here could contact a remote daemon
    # or initialise the administrator's graph. The supervisor tests its own.
    if [ "$runtime" = docker ]; then
        for tool in docker dockerd containerd; do
            command -v "$tool" >/dev/null || die "Missing $tool. Install Docker Engine with a local dockerd and containerd for Trine's private runtime."
        done
    else
        command -v podman >/dev/null || die "Install local Podman to run Trine's containers."
    fi
    command -v timeout >/dev/null || die "Install coreutils for the runtime health check."
    command -v bash >/dev/null || die "Install bash for container network setup."
    disk_tool_package() {
        case $1 in
            setsid | nsenter | losetup) echo util-linux ;;
            mount | umount)
                if command -v apt-get >/dev/null; then echo mount; else echo util-linux; fi ;;
            mkfs.ext4 | resize2fs | e2fsck) echo e2fsprogs ;;
        esac
    }
    missing_packages=
    for tool in setsid nsenter losetup mount umount mkfs.ext4 resize2fs e2fsck; do
        if ! command -v "$tool" >/dev/null; then
            package=$(disk_tool_package "$tool")
            case " $missing_packages " in
                *" $package "*) ;;
                *) missing_packages="$missing_packages $package" ;;
            esac
        fi
    done
    if [ -n "$missing_packages" ]; then
        if command -v apt-get >/dev/null; then
            apt-get update -q || :
            # Word splitting is intended: each name is a package.
            # shellcheck disable=SC2086
            apt-get install -y $missing_packages || :
        elif command -v dnf >/dev/null; then
            # shellcheck disable=SC2086
            dnf install -y $missing_packages || :
        fi
    fi
    for tool in setsid nsenter losetup mount umount mkfs.ext4 resize2fs e2fsck; do
        command -v "$tool" >/dev/null || die "Missing $tool. Install util-linux, mount and e2fsprogs for container disk limits."
    done
    if [ ! -c /dev/loop-control ] && command -v modprobe >/dev/null; then
        modprobe loop || :
    fi
    losetup --find >/dev/null || die "Trine needs a free Linux loop device to enforce app disk limits. Check /dev/loop-control."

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

data=${TRINE_DATA_DIR:-/var/lib/trine}
if [ -z "${TRINE_DATA_DIR:-}" ] && [ -f /etc/trine/standalone-data ]; then
    data=$(cat /etc/trine/standalone-data)
fi
before=
if [ -f "$data/trine.db" ] || [ -f /var/lib/trine/trine.db ] || [ -f /var/db/trine/trine.db ]; then before=yes; fi
if [ "$(uname -s)" = Darwin ]; then
    tar -xzf "$package" -C "$work"
    "$work/trine/install"
elif [ -n "$standalone" ]; then
    # Extract the verified distribution package without registering its VM units.
    case $package in
        *.deb) dpkg-deb -x "$package" "$work/root" ;;
        *.rpm)
            command -v rpm2cpio >/dev/null && command -v cpio >/dev/null ||
                die "Install rpm2cpio and cpio to extract the Fedora package."
            mkdir "$work/root"
            rpm2cpio "$package" >"$work/package.cpio"
            (cd "$work/root" && cpio --quiet -idm --no-absolute-filenames <"$work/package.cpio") ;;
        *) die "A standalone install needs the full .deb or .rpm package for this host." ;;
    esac
    payload=$work/root/usr
    [ -x "$payload/bin/trine" ] && [ -x "$payload/lib/trine/restic" ] &&
        [ -f "$payload/share/trine/web/index.html" ] && [ -d "$payload/share/trine/apps" ] ||
        die "The package is missing the server, dashboard, apps or backup program."
    "$payload/bin/trine" serve --help 2>&1 | grep -q -e '--data-dir' ||
        die "This package predates standalone support. Use a build that includes trine serve."

    case $data in
        /*) ;;
        *) die "TRINE_DATA_DIR must be a dedicated absolute path." ;;
    esac
    [ "$data" != / ] && [ "$data" = "$(realpath -m -- "$data")" ] &&
        [ "$(printf '%s' "$data" | tr -d '[:cntrl:]')" = "$data" ] ||
        die "Use a dedicated absolute TRINE_DATA_DIR without links, control characters or '..'."
    if [ -f /etc/trine/standalone-data ]; then
        [ "$(cat /etc/trine/standalone-data)" = "$data" ] ||
            die "This installation already uses another data folder. Keep its original TRINE_DATA_DIR."
    elif [ ! -f "$data/trine.db" ] && [ -d "$data" ]; then
        # Removing Trine deletes the whole folder. An owner may have put these there before.
        others=$(find "$data" -mindepth 1 -maxdepth 1 ! -name config.toml ! -name image-limit-mib ! -name lost+found)
        [ -z "$others" ] || die "There are other files in $data. Choose a new folder as TRINE_DATA_DIR."
    fi
    if [ ! -e "$data/image-store.ext4" ]; then
        for marker in "$data"/apps/*/container-runtime; do
            [ ! -e "$marker" ] || die "Stop all apps with the existing Trine installation before switching to a private image store."
        done
    fi
    [ ! -L /etc/trine ] || die "/etc/trine must be a real directory."
    install -d -m755 /etc/trine /usr/local/bin /usr/local/lib/trine /usr/local/share/trine
    install -m755 "$payload/bin/trine" /usr/local/bin/trine.new
    mv -f /usr/local/bin/trine.new /usr/local/bin/trine
    cp -a "$payload/lib/trine/." /usr/local/lib/trine/
    cp -a "$payload/share/trine/." /usr/local/share/trine/
    printf '%s\n' "$data" >"$work/standalone-data"
    printf '%s\n' "$runtime" >"$work/standalone-runtime"
    install -m644 "$work/standalone-data" "$work/standalone-runtime" /etc/trine/
    export PATH=/usr/local/lib/trine:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin
    export TRINE_DATA_DIR="$data" TRINE_STANDALONE=1 TRINE_ISOLATION="$runtime"
    unset TRINE_SOCKET TRINE_KEY TRINE_TOKEN TRINE_TOKEN_FILE TRINE_CONFIG TRINE_RUN_DIR
    unset TRINE_PROGRAMS TRINE_APPS TRINE_PAGES
    if [ "$boot" = systemd ]; then
        cat >"$work/trine-standalone.service" <<'UNIT'
[Unit]
Description=Trine standalone server
After=network-online.target
Conflicts=trine-engine.service trine-web.service trine-door.service trine-proxy.service

[Service]
Type=exec
Environment=PATH=/usr/local/lib/trine:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin
Environment=TRINE_STANDALONE=1
ExecStart=/usr/local/bin/trine serve
Delegate=yes
Restart=on-failure
RestartSec=3
LimitCORE=0

[Install]
WantedBy=multi-user.target
UNIT
        install -m644 "$work/trine-standalone.service" /etc/systemd/system/
        systemctl daemon-reload
        systemctl enable trine-standalone.service
        systemctl restart trine-standalone.service
    else
        if [ -S "$data/run/serve.sock" ]; then
            trine serve --stop || die "Couldn't stop the existing supervisor for $data."
        fi
        # An agent's shell may end everything it started, once the command is over.
        setsid nohup trine serve </dev/null >/var/log/trine-serve.log 2>&1 &
        supervisor=$!
    fi
elif command -v apt-get >/dev/null; then
    apt-get update -q || echo "Couldn't refresh the package lists. Trying with the ones there are." >&2
    # Their own settings file stays. Else dpkg asks about it, and the script itself may be on the input.
    DEBIAN_FRONTEND=noninteractive apt-get install -y -o Dpkg::Options::=--force-confold "$package" </dev/null
else
    dnf install -y "$package"
fi

# A first standalone start also formats the image store and prepares the
# private container runtime before the engine can accept connections.
attempts=10
if [ -n "$standalone" ]; then attempts=90; fi
while [ "$attempts" -gt 0 ]; do
    attempts=$((attempts - 1))
    if [ -n "${supervisor:-}" ] && ! kill -0 "$supervisor" 2>/dev/null; then
        die "Trine stopped during startup. Check /var/log/trine-serve.log."
    fi
    if [ -n "${standalone:-}" ]; then
        trine doctor >"$work/checks" 2>&1 || :
        if grep -q '^ok *socket ' "$work/checks" && grep -q '^ok *web ' "$work/checks"; then
            break
        fi
    elif trine doctor >/dev/null 2>&1; then
        break
    fi
    sleep 1
done
echo
echo "Checking this box:"
if [ -n "${standalone:-}" ]; then
    grep -v '^ok ' "$work/checks" || :
    grep -q '^ok *socket ' "$work/checks" && grep -q '^ok *web ' "$work/checks" ||
        die "The server or dashboard failed to start. See the service logs in $data/logs."
else
    trine doctor | grep -v '^ok ' || :
fi
echo
if [ -n "$try" ]; then
    trine set-up --try
elif [ -n "$before" ]; then
    echo "Trine is installed again, with your apps and settings as they were."
    echo "If you forgot the password, or never set one: sudo trine setup-code"
# The script itself may be on the input. What comes out may also go to a file, which is no place for a code.
elif [ ! -t 1 ] || ! (: </dev/tty) 2>/dev/null || ! trine set-up </dev/tty; then
    echo
    trine setup-code
fi
