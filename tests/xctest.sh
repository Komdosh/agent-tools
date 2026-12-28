#!/usr/bin/env bash
set -euo pipefail
reader=$(realpath "${1:-target/debug/agent-test-results}")
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cd "$work"
mkdir -p Tests/ShopTests Sources/Shop
touch Sources/Shop/Shop.swift
cat >Package.swift <<'SWIFT'
// swift-tools-version: 5.9
import PackageDescription
let package = Package(name: "Shop", products: [.library(name: "Shop", targets: ["Shop"])], targets: [.target(name: "Shop"), .testTarget(name: "ShopTests", dependencies: ["Shop"])])
SWIFT
cat >Tests/ShopTests/ShopTests.swift <<'SWIFT'
import XCTest
final class ShopTests: XCTestCase {
    func testReady() {}
    func testBusy() { XCTFail("PRIVATE") }
    func testSlow() throws { throw XCTSkip() }
}
SWIFT
code=0
xcodebuild test -scheme Shop -derivedDataPath build -destination platform=macOS -resultBundlePath shop.xcresult >build.log 2>&1 || code=$?
if [[ $code != 65 ]]; then
	tail -40 build.log
	exit 1
fi
xcrun xcresulttool get test-results tests --path shop.xcresult >shop.json
for file in shop.xcresult shop.json; do
	code=0
	"$reader" --input "$file" >result.json || code=$?
	cat result.json
	[[ $code == 1 ]] || exit 1
	jq -e '.status == "fail" and .warnings == []' result.json
	jq -e '.data | .total == 3 and .failed == 1 and .skipped == 1 and .passed == 1 and (.failures[0].name | contains("testBusy"))' result.json
	! grep -q PRIVATE result.json || exit 1
done
