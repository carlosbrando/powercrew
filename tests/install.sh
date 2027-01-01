#!/bin/sh
# Tests install.sh with a made-up release, a made-up home and made-up system tools. Needs no network and touches
# nothing outside a temporary folder. Usage: tests/install.sh
# shellcheck disable=SC2088 # The installer says the tilde itself.
set -eu

installer=$(cd "$(dirname "$0")/.." && pwd)/install.sh
place=$(mktemp -d "${TMPDIR:-/tmp}/powercrew-test.XXXXXX")
trap 'rm -rf "$place"' EXIT
tools=$place/tools
release=$place/release
temporary=$place/tmp
said=$place/said
failures=0

fake() {
    cat >"$tools/$1"
    chmod +x "$tools/$1"
}

make_tools() {
    mkdir -p "$tools"
    fake uname <<'TOOL'
#!/bin/sh
case $1 in -s) echo "$FAKE_SYSTEM" ;; -m) echo "$FAKE_MACHINE" ;; esac
TOOL
    fake id <<'TOOL'
#!/bin/sh
echo "$FAKE_USER"
TOOL
    fake sysctl <<'TOOL'
#!/bin/sh
[ "$2" = sysctl.proc_translated ] && echo "$FAKE_TRANSLATED"
TOOL
    fake sw_vers <<'TOOL'
#!/bin/sh
[ "$1" = -productVersion ] && echo "$FAKE_MACOS"
TOOL
    fake defaults <<'TOOL'
#!/bin/sh
echo "$FAKE_LOCALE"
TOOL
    # GitHub, as far as the installer knows it: the latest release is 9.9.9.
    fake curl <<'TOOL'
#!/bin/sh
echo "curl $*" >>"$FAKE_CALLS"
while [ $# -gt 1 ]; do
    [ "$1" = -o ] && to=$2
    shift
done
releases=https://github.com/carlosbrando/powercrew/releases
case $1 in
"$releases/latest/download/SHA256SUMS") printf '%s' "$FAKE_LATEST" ;;
"$releases/download/v9.9.9/"*) cp "$FAKE_RELEASE/${1##*/}" "$to" ;;
*) exit 22 ;;
esac
TOOL
}

# A release with this version. The second argument is what the made-up powercrew does when it starts.
make_release() {
    rm -rf "$release"
    mkdir -p "$release/inside"
    cat >"$release/inside/powercrew" <<PROGRAM
#!/bin/sh
${2:-:}
if [ "\$1" = --version ]; then echo "powercrew $1"; else echo "powercrew \$* (\$POWERCREW_LANG)" >>"\$FAKE_CALLS"; fi
PROGRAM
    chmod +x "$release/inside/powercrew"
    echo notices >"$release/inside/NOTICE"
    for target in aarch64-apple-darwin x86_64-unknown-linux-gnu; do
        tar -czf "$release/powercrew-$target.tar.gz" -C "$release/inside" powercrew NOTICE
    done
    sum_release
}

sum_release() {
    if command -v shasum >/dev/null; then sum='env LC_ALL=C shasum -a 256'; else sum=sha256sum; fi
    (cd "$release" && $sum powercrew-*.tar.gz >SHA256SUMS)
}

# Starts a test: an empty home on an Apple silicon Mac, and release 1.2.3.
test_that() {
    name=$1
    home="$place/home"
    begin
}

begin() {
    rm -rf "$place"/home* "$temporary"
    mkdir -p "$home" "$temporary"
    : >"$place/calls"
    make_release 1.2.3
}

# Runs the installer as `curl ... | sh` does. Arguments are variables that change the circumstances.
install() {
    env -i PATH="$tools:/usr/bin:/bin:/usr/sbin:/sbin" HOME="$home" TMPDIR="$temporary" LANG=en_US.UTF-8 \
        FAKE_SYSTEM=Darwin FAKE_MACHINE=arm64 FAKE_USER=501 FAKE_TRANSLATED=0 FAKE_LOCALE=en_US \
        FAKE_MACOS=15.0 \
        FAKE_CALLS="$place/calls" FAKE_RELEASE="$release" \
        FAKE_LATEST=https://github.com/carlosbrando/powercrew/releases/download/v9.9.9/SHA256SUMS \
        POWERCREW_DOWNLOADS="$release" "$@" sh <"${script:-$installer}" >"$said" 2>&1
}

check() {
    if "$@"; then return; fi
    failures=$((failures + 1))
    printf 'FAILED: %s: %s\n' "$name" "$*"
    sed 's/^/    | /' "$said"
}

works() { install "$@"; }
refuses() { ! install "$@"; }
says() { grep -qF -- "$1" "$said"; }
says_nothing_of() { ! says "$1"; }
called() { [ "$(cat "$place/calls")" = "$1" ]; }
# Everything in the home, one path per line.
home_has() { [ "$(cd "$home" && find . ! -name . | LC_ALL=C sort | tr '\n' ' ')" = "$*${*:+ }" ]; }
uses_version() { [ "$(readlink "$home/.powercrew/bin/powercrew")" = "../versions/$1/powercrew" ]; }
is_private() { [ -n "$(find "$1" -prune -perm 700)" ]; }
left_nothing_behind() { [ -z "$(ls -A "$temporary")" ]; }
lines_said() { [ "$(wc -l <"$said")" -eq "$1" ]; }

installed_files='./.powercrew ./.powercrew/bin ./.powercrew/bin/powercrew ./.powercrew/versions ./.powercrew/versions/1.2.3 ./.powercrew/versions/1.2.3/powercrew'

make_tools

test_that "a first installation leaves one private folder and a running service"
check works
# shellcheck disable=SC2086 # One argument per path.
check home_has $installed_files
check is_private "$home/.powercrew"
check uses_version 1.2.3
check called "powercrew service install (en)"
check left_nothing_behind
check lines_said 4
check says "Powercrew 1.2.3 is installed in ~/.powercrew."
check says "it only observes"
check says "~/.powercrew/bin/powercrew doctor"
check says "~/.powercrew/bin/powercrew uninstall"
check says_nothing_of "$place"

test_that "installing again keeps the settings and goes to the new version"
check works
echo 'mode = "full"' >"$home/.powercrew/config.toml"
check works
check uses_version 1.2.3
make_release 1.10.0
check works
check uses_version 1.10.0
check grep -q full "$home/.powercrew/config.toml"
check test -x "$home/.powercrew/versions/1.2.3/powercrew"
check left_nothing_behind

test_that "a download that does not match its checksum is not installed"
echo more >>"$release/powercrew-aarch64-apple-darwin.tar.gz"
check refuses
check says "does not match its checksum"
check home_has
check left_nothing_behind
make_release 1.2.3
check works
make_release 2.0.0
echo more >>"$release/powercrew-aarch64-apple-darwin.tar.gz"
check refuses
check uses_version 1.2.3
make_release 2.0.0
grep -v apple "$release/SHA256SUMS" >"$release/sums"
mv "$release/sums" "$release/SHA256SUMS"
check refuses
check says "does not match its checksum"

test_that "an archive cut short is not installed"
whole=$release/powercrew-aarch64-apple-darwin.tar.gz
head -c 60 "$whole" >"$release/cut"
mv "$release/cut" "$whole"
check refuses
check says "does not match its checksum"
sum_release
check refuses
check says "could not be unpacked"
check home_has
check left_nothing_behind

test_that "a script cut short does nothing"
script=$place/cut.sh
size=$(wc -c <"$installer")
# The last ones cut the call to `main` itself: before it, inside its name and inside its argument.
for part in 200 1500 3000 $((size / 2)) $((size - 200)) $((size - 10)) $((size - 7)) $((size - 2)); do
    head -c "$part" "$installer" >"$script"
    install || true
    check home_has
    check called ""
    check left_nothing_behind
done
script=

test_that "a missing file is said"
rm "$release/SHA256SUMS"
check refuses
check says "There is no SHA256SUMS in that folder"
check home_has

test_that "other computers get a clear answer"
check refuses FAKE_MACHINE=x86_64
check says "Intel processor"
check refuses FAKE_SYSTEM=Linux FAKE_MACHINE=aarch64
check says "Linux aarch64"
check refuses FAKE_SYSTEM=FreeBSD FAKE_MACHINE=amd64
check says "FreeBSD amd64"
check home_has
check called ""

test_that "a macOS that is too old gets a clear answer"
check refuses FAKE_MACOS=14.8.3
check says "Powercrew needs macOS 15 or newer, and this Mac has 14.8.3. Nothing was installed."
check home_has
check called ""
check works FAKE_MACOS=26.7.3
check uses_version 1.2.3

test_that "a shell under Rosetta is still an Apple silicon Mac"
rm "$release/powercrew-x86_64-unknown-linux-gnu.tar.gz"
check works FAKE_MACHINE=x86_64 FAKE_TRANSLATED=1
check uses_version 1.2.3

test_that "Linux gets its own program and starts no service"
rm "$release/powercrew-aarch64-apple-darwin.tar.gz"
check works FAKE_SYSTEM=Linux FAKE_MACHINE=x86_64
check uses_version 1.2.3
check called ""
check says "~/.powercrew/bin/powercrew service run"

test_that "a home with spaces works"
home="$place/home of one"
begin
mkdir -p "$home/.local/bin"
check works
check uses_version 1.2.3
check test -x "$home/.local/bin/powercrew"
check says "~/.powercrew/bin/powercrew doctor"
check works POWERCREW_HOME="$home/my crew"
check test -x "$home/my crew/bin/powercrew"
check says "~/'my crew/bin/powercrew' doctor"

test_that "the short name is offered when the shell finds it"
mkdir -p "$home/.local/bin"
check works PATH="$home/.local/bin:$tools:/usr/bin:/bin:/usr/sbin:/sbin"
check says ": powercrew doctor"
check test "$(readlink "$home/.local/bin/powercrew")" = "$home/.powercrew/bin/powercrew"
check works PATH="$home/.powercrew/bin:$tools:/usr/bin:/bin:/usr/sbin:/sbin"
check says ": powercrew doctor"

test_that "a powercrew that is already in ~/.local/bin stays as it is"
mkdir -p "$home/.local/bin"
echo mine >"$home/.local/bin/powercrew"
check works
check grep -qx mine "$home/.local/bin/powercrew"
check says "~/.powercrew/bin/powercrew doctor"
ln -sf /nowhere "$home/.local/bin/powercrew"
check works
check test "$(readlink "$home/.local/bin/powercrew")" = /nowhere

test_that "a ~/.local/bin that belongs to somebody else does not end the installation"
mkdir -p "$home/.local/bin"
# Root can write anywhere, so the refusal is made up.
fake ln <<'TOOL'
#!/bin/sh
case $3 in */.local/bin/*) echo "ln: Permission denied" >&2 && exit 1 ;; esac
exec /bin/ln "$@"
TOOL
check works
check called "powercrew service install (en)"
check says "~/.powercrew/bin/powercrew doctor"
check says_nothing_of "Permission denied"
rm "$tools/ln"

test_that "it refuses to run as root"
check refuses FAKE_USER=0
check says "without sudo"
check home_has

test_that "it speaks the language of the person"
check works LANG=pt_BR.UTF-8
check says "O Powercrew 1.2.3 foi instalado em ~/.powercrew."
check called "powercrew service install (pt)"
check works FAKE_LOCALE=pt_BR
check says "foi instalado"
check works FAKE_LOCALE=pt_BR POWERCREW_LANG=en
check says "is installed"
check works LC_ALL=C LANG=pt_BR.UTF-8
check says "is installed"

test_that "a chosen version is the one that gets installed"
check refuses POWERCREW_VERSION=1.0.0
check says "The download is version 1.2.3, not 1.0.0."
check home_has
check works POWERCREW_VERSION=v1.2.3
check uses_version 1.2.3

test_that "only https and folders are accepted"
for address in http://example.com/files ftp://example.com releases ./releases; do
    check refuses POWERCREW_DOWNLOADS="$address"
    check says "https:// address or the full path"
done
check works POWERCREW_DOWNLOADS="file://$release"
check refuses POWERCREW_HOME=somewhere
check says "absolute path"

test_that "a folder with other things in it is left alone"
folder="$home/my things"
mkdir "$folder"
for thing in letter.txt config.toml .hidden "bin/my script" jobs/novel.txt versions/1.0 versions/1.0/python backups/photo update/photo "a
b"; do
    mkdir -p "$(dirname "$folder/$thing")"
    echo mine >"$folder/$thing"
    chmod 755 "$folder"
    check refuses POWERCREW_HOME="$folder"
    check says "There are other things in ~/'my things'."
    check test "$(find "$folder" -type f)" = "$folder/$thing"
    check test -z "$(find "$folder" -prune -perm 700)"
    rm -r "$folder"
    mkdir "$folder"
done
mkdir "$folder/bin"
echo mine >"$folder/bin/powercrew"
echo mine >"$folder/bin/another"
check refuses POWERCREW_HOME="$folder"
check called ""
check left_nothing_behind

test_that "a folder that is empty or has only ours in it is used"
mkdir -p "$home/.powercrew"
check works
echo mine >"$home/.powercrew/notes.txt"
ln -s nowhere "$home/.powercrew/bin/.powercrew.new"
check works
rm -r "$home/.powercrew"
# Cut short, and used before by a program that somebody built.
mkdir -p "$home/.powercrew/bin" "$home/.powercrew/versions/.new.1" "$home/.powercrew/versions/1.2.2" \
    "$home/.powercrew/jobs"
for file in versions/.new.1/powercrew versions/1.2.2/powercrew config.toml powercrew.db powercrew.db-wal service.log service.lock solo.lock \
    jobs/job-1-2.log .DS_Store; do
    : >"$home/.powercrew/$file"
done
check works
check uses_version 1.2.3
mkdir "$home/crew"
: >"$home/crew/config.toml"
: >"$home/crew/powercrew.db"
check works POWERCREW_HOME="$home/crew"

test_that "GitHub is asked for the latest version, over https only"
make_release 9.9.9
check works POWERCREW_DOWNLOADS=
check uses_version 9.9.9
check test "$(grep -c "^curl --proto =https " "$place/calls")" = 3
check test "$(grep -c "^curl " "$place/calls")" = 3
check works POWERCREW_DOWNLOADS= POWERCREW_VERSION=9.9.9 FAKE_LATEST=
check refuses POWERCREW_DOWNLOADS= POWERCREW_VERSION=9.9.8
check says "Could not get https://github.com/carlosbrando/powercrew/releases/download/v9.9.8/SHA256SUMS."
check refuses POWERCREW_DOWNLOADS= FAKE_LATEST=
check says "Could not find the latest version"

test_that "a program that does not start is not installed"
make_release 1.2.3 'exit 1'
check refuses
check says "does not start on this computer"
check home_has
for version in ../../elsewhere 2.0.0-rc.1; do
    make_release "$version"
    check refuses
    check says "does not say which version"
    check home_has
done

test_that "a service that does not start is said, and the program stays to find out why"
# shellcheck disable=SC2016 # For the made-up program to expand.
make_release 1.2.3 '[ "$1" != service ] || exit 1'
check refuses
check says "its background service did not start. To see why: ~/.powercrew/bin/powercrew doctor"
check uses_version 1.2.3
check left_nothing_behind

if [ "$failures" -gt 0 ]; then
    echo "$failures checks failed"
    exit 1
fi
echo "The installer works."
