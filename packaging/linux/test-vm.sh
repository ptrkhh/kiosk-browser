#!/usr/bin/env bash
# On GitHub's Ubuntu machine: test-vm.sh IMAGE [arguments of test-vm.py]
# IMAGE is a path on cloud-images.ubuntu.com, such as noble/release/ubuntu-24.04.
set -euo pipefail
image=$1
shift
sudo apt-get update -q
sudo apt-get install -yq --no-install-recommends qemu-system-x86 qemu-utils cloud-image-utils
sudo chmod 666 /dev/kvm
curl -fsSL -o ubuntu.img "https://cloud-images.ubuntu.com/releases/$image-server-cloudimg-amd64.img"
python3 packaging/linux/test-vm.py --image ubuntu.img --deb kiosk_*_amd64.deb --screens screens "$@"
