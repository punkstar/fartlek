#!/bin/bash
# Spike S-1, questions 9 to 12. What a job can do as this account. Usage: jobs.sh <directory> <arrangement>
set -u
out="$1/jobs-$2.txt"
work="$HOME/fartlek-spike-work"
rm -rf "$work" && mkdir -p "$work" && cd "$work" || exit 1
try() {
  local what="$1" from; shift
  from=$(date +%s)
  echo "=== $what: $*"
  # macOS has no timeout(1). One that never ends must not hold up the rest.
  /usr/bin/perl -e 'alarm shift; exec @ARGV or die "cannot run it: $!\n"' 300 "$@" 2>&1 | tail -25
  echo "--- exit ${PIPESTATUS[0]}, $(($(date +%s) - from)) seconds"
}
{
  echo "arrangement: $2, $(id), session $(launchctl managername 2>&1)"
  try "Xcode" xcodebuild -version
  try "command line tools" xcrun --find clang

  mkdir -p pkg/Sources/Spike pkg/Tests/SpikeTests
  printf '%s\n' '// swift-tools-version:5.5' 'import PackageDescription' \
    'let package = Package(name: "Spike", products: [.library(name: "Spike", targets: ["Spike"])], targets: [.target(name: "Spike"), .testTarget(name: "SpikeTests", dependencies: ["Spike"])])' >pkg/Package.swift
  echo 'public func two() -> Int { 2 }' >pkg/Sources/Spike/Spike.swift
  printf '%s\n' 'import XCTest' '@testable import Spike' \
    'final class SpikeTests: XCTestCase { func testTwo() { XCTAssertEqual(two(), 2) } }' >pkg/Tests/SpikeTests/SpikeTests.swift
  cd pkg || exit 1
  try "its schemes" xcodebuild -list
  try "build and test for the Mac" xcodebuild -scheme Spike -destination platform=macOS -derivedDataPath "$work/derived" test
  cd ..

  try "simulators" xcrun simctl list runtimes
  kind=$(xcrun simctl list devicetypes 2>/dev/null | sed -n 's/.*(\(com.apple.CoreSimulator.SimDeviceType.iPhone[^)]*\)).*/\1/p' | head -1)
  if [ -n "$kind" ] && device=$(xcrun simctl create fartlek-spike "$kind" 2>&1); then
    try "boot a simulator" xcrun simctl boot "$device"
    try "wait for it" xcrun simctl bootstatus "$device"
    cd pkg || exit 1
    try "test in it" xcodebuild -scheme Spike -destination "id=$device" -derivedDataPath "$work/derived-ios" test
    cd ..
    try "delete it" sh -c "xcrun simctl shutdown '$device'; xcrun simctl delete '$device'"
  else
    echo "=== no iOS simulator to try: device type '$kind', ${device:-not tried}"
  fi

  keychain="$work/fartlek-spike.keychain-db"
  try "create a keychain" security create-keychain -p spike "$keychain"
  try "unlock it" security unlock-keychain -p spike "$keychain"
  printf '%s\n' '[req]' 'distinguished_name=dn' 'x509_extensions=ext' 'prompt=no' '[dn]' 'CN=fartlek-spike' \
    '[ext]' 'keyUsage=critical,digitalSignature' 'extendedKeyUsage=critical,codeSigning' >cert.cnf
  try "make a certificate" /usr/bin/openssl req -x509 -newkey rsa:2048 -nodes -days 2 -config cert.cnf -keyout key.pem -out cert.pem
  try "pack it" /usr/bin/openssl pkcs12 -export -inkey key.pem -in cert.pem -out id.p12 -passout pass:spike
  try "import it" security import id.p12 -k "$keychain" -P spike -T /usr/bin/codesign
  try "allow codesign to use it" security set-key-partition-list -S apple-tool:,apple: -s -k spike "$keychain"
  try "which identities there are" security find-identity -p codesigning "$keychain"
  cp /bin/ls signed
  # The certificate is trusted by nobody. If codesign refuses for that reason, the keychain itself worked.
  try "sign with it" codesign --force --keychain "$keychain" --sign fartlek-spike signed
  try "sign with no certificate" codesign --force --sign - signed
  try "delete the keychain" security delete-keychain "$keychain"

  brew=$(command -v /opt/homebrew/bin/brew /usr/local/bin/brew | head -1)
  if [ -n "$brew" ]; then
    try "Homebrew's version" "$brew" --version
    try "what it has" "$brew" list --formula
    for tool in tree zstd sqlite3 openssl; do
      [ -x "$(dirname "$brew")/$tool" ] && try "run an installed tool" "$(dirname "$brew")/$tool" --version
    done
  else
    echo "=== no Homebrew here"
  fi
  echo "=== finished"
} >"$out" 2>&1
rm -rf "$work"
