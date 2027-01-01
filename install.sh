#!/bin/sh
# Installs Powercrew for the current user, in one folder and without sudo:
#
#   curl -fsSL https://raw.githubusercontent.com/carlosbrando/powercrew/main/install.sh | sh
#
# Settings, all optional:
#   POWERCREW_HOME       where it lives, instead of ~/.powercrew: a new or an empty folder
#   POWERCREW_VERSION    a version such as 0.1.0, instead of the latest
#   POWERCREW_DOWNLOADS  what holds the files of one release, instead of GitHub: an https:// address or a folder
#   POWERCREW_LANG       en or pt, instead of the language of the system

REPOSITORY=https://github.com/carlosbrando/powercrew
# The oldest one that the release is built for and tried on.
OLDEST_MACOS=15

# Everything happens in `main`, called on the last line: a download that was cut short does nothing.
main() {
    set -eu
    umask 077
    system=$(uname -s)
    lang=$(language)
    [ "$(id -u)" -ne 0 ] || fail \
        "Run this as yourself, without sudo. Powercrew needs no special powers." \
        "Rode isto com o seu usuário, sem sudo. O Powercrew não precisa de poderes especiais."
    [ -n "${HOME:-}" ] || fail "HOME is not set." "A variável HOME não está definida."
    home=${POWERCREW_HOME:-$HOME/.powercrew}
    case $home in
    /*) ;;
    *) fail "POWERCREW_HOME must be an absolute path." "POWERCREW_HOME precisa ser um caminho completo." ;;
    esac
    refuse_a_folder_in_use
    target=$(target)
    refuse_an_old_macos
    archive=powercrew-$target.tar.gz
    downloads=$(downloads)

    work=$(mktemp -d "${TMPDIR:-/tmp}/powercrew.XXXXXX")
    staged=$home/versions/.new.$$
    trap clean EXIT
    trap 'exit 1' HUP INT TERM

    say "Downloading Powercrew..." "Baixando o Powercrew..."
    download SHA256SUMS
    download "$archive"
    verify

    mkdir -p "$home/bin" "$staged"
    chmod 700 "$home"
    unpack
    version=$(version_inside)
    check_version
    switch_to_version
    link_command
    start_service
    report
}

language() {
    case ${POWERCREW_LANG:-${LC_ALL:-${LC_MESSAGES:-${LANG:-}}}} in
    [Pp][Tt]*) echo pt && return ;;
    esac
    if [ -z "${POWERCREW_LANG:-}" ] && [ "$system" = Darwin ]; then
        case $(defaults read -g AppleLocale 2>/dev/null) in
        [Pp][Tt]*) echo pt && return ;;
        esac
    fi
    echo en
}

# Takes a text in English and in Portuguese.
say() {
    if [ "$lang" = pt ]; then printf '%s\n' "$2"; else printf '%s\n' "$1"; fi
}

fail() {
    say "$1" "$2" >&2
    exit 1
}

# It gets closed to other users, and `powercrew uninstall` removes it whole, so nothing else may live in it.
refuse_a_folder_in_use() {
    [ -e "$home" ] || return 0
    # An installation has nothing but the program in `bin`, and the personal folder that is called so has more.
    programs=$(cd "$home" && find bin ! -name bin ! -name .powercrew.new ! -name .DS_Store 2>/dev/null) || programs=
    [ "$programs" != bin/powercrew ] || return 0
    # Many programs have a file with this name.
    settings=./config.toml
    [ "$home" = "$HOME/.powercrew" ] || [ -e "$home/powercrew.db" ] || settings=
    # What an installation that was cut short leaves, and what a powercrew that was never installed writes.
    other=$(cd "$home" && find . ! -name . ! -name .DS_Store ! -path ./bin ! -path ./versions \
        ! -path './versions/.new.*' ! -path './versions/[0-9]*/powercrew' ! \( -path './versions/*' -type d \) \
        ! -path "$settings" ! -path './powercrew.d*' ! -path './service.*' ! -path ./solo.lock \
        ! -path ./jobs ! -path './jobs/job-*' | head -n 1)
    [ -z "$other" ] || fail \
        "There are other things in $(typed "$home"). Powercrew needs a folder of its own: set POWERCREW_HOME to a new or an empty one. Nothing was installed." \
        "Há outras coisas em $(typed "$home"). O Powercrew precisa de uma pasta só dele: aponte POWERCREW_HOME para uma nova ou vazia. Nada foi instalado."
}

target() {
    machine=$(uname -m)
    # A shell under Rosetta says that an Apple silicon Mac is an Intel one.
    if [ "$system" = Darwin ] && [ "$(sysctl -n sysctl.proc_translated 2>/dev/null)" = 1 ]; then
        machine=arm64
    fi
    case $system/$machine in
    Darwin/arm64) echo aarch64-apple-darwin ;;
    Linux/x86_64) echo x86_64-unknown-linux-gnu ;;
    Darwin/*) fail \
        "This Mac has an Intel processor. Powercrew only works on Macs with Apple silicon (M1 or later)." \
        "Este Mac tem processador Intel. O Powercrew só funciona em Macs com chip da Apple (M1 ou mais novo)." ;;
    *) fail \
        "Powercrew does not work on this computer ($system $machine). It works on Macs with Apple silicon and on Linux with a 64-bit Intel or AMD processor." \
        "O Powercrew não funciona neste computador ($system $machine). Ele funciona em Macs com chip da Apple e em Linux com processador Intel ou AMD de 64 bits." ;;
    esac
}

refuse_an_old_macos() {
    [ "$system" = Darwin ] || return 0
    macos=$(sw_vers -productVersion)
    [ "${macos%%.*}" -ge "$OLDEST_MACOS" ] || fail \
        "Powercrew needs macOS $OLDEST_MACOS or newer, and this Mac has $macos. Nothing was installed." \
        "O Powercrew precisa do macOS $OLDEST_MACOS ou mais novo, e este Mac tem o $macos. Nada foi instalado."
}

# What holds the files of the release.
downloads() {
    case ${POWERCREW_DOWNLOADS:-} in
    https://* | /*) printf '%s\n' "${POWERCREW_DOWNLOADS%/}" && return ;;
    file:///*) printf '%s\n' "${POWERCREW_DOWNLOADS#file://}" && return ;;
    ?*) fail \
        "POWERCREW_DOWNLOADS must be an https:// address or the full path of a folder." \
        "POWERCREW_DOWNLOADS precisa ser um endereço https:// ou o caminho completo de uma pasta." ;;
    esac
    if [ -n "${POWERCREW_VERSION:-}" ]; then
        printf '%s\n' "$REPOSITORY/releases/download/v${POWERCREW_VERSION#v}"
        return
    fi
    # GitHub sends this address on to the same file of the latest release. Asking once, and only for where it is, keeps
    # the two downloads from coming from different releases.
    file=$(fetch -o /dev/null -w '%{redirect_url}' "$REPOSITORY/releases/latest/download/SHA256SUMS") || file=
    case $file in
    https://*/releases/download/v*/SHA256SUMS) printf '%s\n' "${file%/SHA256SUMS}" ;;
    *) fail \
        "Could not find the latest version at $REPOSITORY/releases. Check the internet connection and try again. Nothing was installed." \
        "Não encontrei a versão mais nova em $REPOSITORY/releases. Confira a internet e tente de novo. Nada foi instalado." ;;
    esac
}

fetch() {
    curl --proto '=https' --tlsv1.2 --connect-timeout 20 --retry 3 -fsS "$@"
}

download() {
    case $downloads in
    https://*) fetch -L -o "$work/$1" "$downloads/$1" || fail \
        "Could not get $downloads/$1. Check the internet connection and try again. Nothing was installed." \
        "Não consegui baixar $downloads/$1. Confira a internet e tente de novo. Nada foi instalado." ;;
    *) cp "$downloads/$1" "$work/$1" || fail \
        "There is no $1 in that folder. Nothing was installed." \
        "Não há $1 nessa pasta. Nada foi instalado." ;;
    esac
}

verify() {
    expected=$(awk -v name="$archive" '$2 == name || $2 == "*" name { print $1; exit }' "$work/SHA256SUMS")
    if command -v shasum >/dev/null; then
        # It is a Perl program, and Perl complains about languages it does not know.
        actual=$(LC_ALL=C shasum -a 256 "$work/$archive")
    else
        actual=$(sha256sum "$work/$archive")
    fi
    [ "${actual%% *}" = "$expected" ] || fail \
        "The download does not match its checksum: it is damaged or somebody changed it. Nothing was installed. Try again, and if it repeats, tell us at $REPOSITORY/issues" \
        "O arquivo baixado não bate com a soma de verificação: está danificado ou alguém mexeu nele. Nada foi instalado. Tente de novo e, se repetir, avise em $REPOSITORY/issues"
}

unpack() {
    tar -xzf "$work/$archive" -C "$staged" powercrew || fail \
        "The download could not be unpacked. Nothing was installed." \
        "Não consegui abrir o arquivo baixado. Nada foi instalado."
    chmod 755 "$staged/powercrew"
}

version_inside() {
    said=$("$staged/powercrew" --version) || fail \
        "Powercrew does not start on this computer. Nothing was installed." \
        "O Powercrew não abre neste computador. Nada foi instalado."
    printf '%s\n' "${said#powercrew }"
}

check_version() {
    # It becomes the name of a folder, and `powercrew update` compares it with others.
    case $version in
    [!0-9]* | *[!0-9.]* | '') fail \
        "The download does not say which version it is. Nothing was installed." \
        "O arquivo baixado não diz de que versão é. Nada foi instalado." ;;
    esac
    wanted=${POWERCREW_VERSION:-$version}
    [ "$version" = "${wanted#v}" ] || fail \
        "The download is version $version, not ${wanted#v}. Nothing was installed." \
        "O arquivo baixado é da versão $version, não da ${wanted#v}. Nada foi instalado."
}

# Renames instead of writing over what is there, because the service may be running from it.
switch_to_version() {
    mkdir -p "$home/versions/$version"
    mv -f "$staged/powercrew" "$home/versions/$version/powercrew"
    ln -s "../versions/$version/powercrew" "$staged/link"
    mv -f "$staged/link" "$home/bin/powercrew"
    "$home/bin/powercrew" --version >/dev/null || fail \
        "Powercrew $version was installed and then did not start." \
        "O Powercrew $version foi instalado, mas depois não abriu."
}

# Only a convenience. The folder can belong to root, and then the program is called by its whole path.
link_command() {
    link=$HOME/.local/bin/powercrew
    if [ -d "$HOME/.local/bin" ] && [ ! -e "$link" ] && [ ! -L "$link" ]; then
        ln -s "$home/bin/powercrew" "$link" 2>/dev/null || true
    fi
}

start_service() {
    [ "$system" = Darwin ] || return 0
    POWERCREW_LANG=$lang "$home/bin/powercrew" service install || fail \
        "Powercrew $version is installed, but its background service did not start. To see why: $(command_name) doctor" \
        "O Powercrew $version foi instalado, mas o serviço dele não abriu. Para ver o motivo: $(command_name) doctor"
}

report() {
    say "Powercrew $version is installed in $(typed "$home")." "O Powercrew $version foi instalado em $(typed "$home")."
    if [ "$system" = Darwin ]; then
        say "Until you turn on more, it only observes: it holds nothing and changed no settings of the shell or of the agents." \
            "Enquanto você não ligar mais nada, ele só observa: não segura nada e não mudou configurações do terminal nem dos agentes."
    else
        say "Until you turn on more, it only observes. On Linux its service does not start by itself: $(command_name) service run" \
            "Enquanto você não ligar mais nada, ele só observa. No Linux o serviço não abre sozinho: $(command_name) service run"
    fi
    say "To see how it is doing: $(command_name) doctor    To remove it: $(command_name) uninstall" \
        "Para ver como ele está: $(command_name) doctor    Para remover: $(command_name) uninstall"
}

# `powercrew` when the shell finds it by itself, or where it is.
command_name() {
    found=$(command -v powercrew) || found=
    if [ "$found" = "$home/bin/powercrew" ] || [ "$(readlink "$found" 2>/dev/null)" = "$home/bin/powercrew" ]; then
        echo powercrew
    else
        typed "$home/bin/powercrew"
    fi
}

# A path as one types it in a shell. The `~` keeps the name of the person out of what gets pasted elsewhere.
typed() {
    case $1 in
    "$HOME"/*) start=\~/ rest=${1#"$HOME"/} ;;
    *) start='' rest=$1 ;;
    esac
    case $rest in
    *[!A-Za-z0-9/._-]*) rest="'$rest'" ;;
    esac
    printf '%s\n' "$start$rest"
}

clean() {
    rm -rf "$work" "$staged"
    # These only go away when a failed first installation left them empty.
    rmdir "$home/versions" "$home/bin" "$home" 2>/dev/null || true
}

main "$@"
