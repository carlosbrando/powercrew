#!/bin/sh
# Puts the tools that check this repository in a folder: tools.sh FOLDER TOOL...
# Linux x86_64 only. Each one has a fixed version and a fixed checksum, and changes by hand, here.
set -eu

folder=$1
shift
mkdir -p "$folder"

# The program, the address of its archive and the checksum of that archive. GitHub refuses a download now and then, and
# gives it a moment later.
get() {
    curl --proto '=https' --tlsv1.2 --retry 5 --retry-all-errors -fsSL -o "$folder/$1.archive" "https://github.com/$2"
    echo "$3  $folder/$1.archive" | sha256sum --check --quiet
    mkdir "$folder/$1.files"
    tar -xf "$folder/$1.archive" -C "$folder/$1.files"
    find "$folder/$1.files" -type f -name "$1" -exec mv {} "$folder/$1" \;
    rm -r "$folder/$1.files" "$folder/$1.archive"
}

for tool in "$@"; do
    case $tool in
    actionlint) get actionlint \
        rhysd/actionlint/releases/download/v1.7.12/actionlint_1.7.12_linux_amd64.tar.gz \
        8aca8db96f1b94770f1b0d72b6dddcb1ebb8123cb3712530b08cc387b349a3d8 ;;
    cargo-about) get cargo-about \
        EmbarkStudios/cargo-about/releases/download/0.9.3/cargo-about-0.9.3-x86_64-unknown-linux-musl.tar.gz \
        3ad1e94ea1e63d69d1961f4fb15ccbbe9575d906111f96d2cb4dce6df48f71b4 ;;
    cargo-deny) get cargo-deny \
        EmbarkStudios/cargo-deny/releases/download/0.22.3/cargo-deny-0.22.3-x86_64-unknown-linux-musl.tar.gz \
        f035cdae94653ba549241b4ef9e442b35649e9f7f5c1ee462381571763a9ff8c ;;
    gitleaks) get gitleaks \
        gitleaks/gitleaks/releases/download/v8.30.1/gitleaks_8.30.1_linux_x64.tar.gz \
        551f6fc83ea457d62a0d98237cbad105af8d557003051f41f3e7ca7b3f2470eb ;;
    shellcheck) get shellcheck \
        koalaman/shellcheck/releases/download/v0.12.0/shellcheck-v0.12.0.linux.x86_64.tar.xz \
        28827970d4166f58329182a0593f506ea54b40e34f18414ff43392baff9dc754 ;;
    *) echo "unknown tool: $tool" >&2 && exit 1 ;;
    esac
done
