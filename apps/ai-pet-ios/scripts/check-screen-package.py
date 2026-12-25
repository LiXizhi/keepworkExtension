#!/usr/bin/env python3
"""Verify a local iOS app and its embedded broadcast extension. No installation."""
from pathlib import Path
import plistlib
import sys


def plist(path):
    with path.open("rb") as file:
        return plistlib.load(file)


def check(condition, message):
    if not condition:
        raise SystemExit("FAIL " + message)


if len(sys.argv) != 2:
    raise SystemExit("Usage: python3 scripts/check-screen-package.py /path/to/AIPetDevelopment.app")

app = Path(sys.argv[1])
host = plist(app / "Info.plist")
extension = app / "PlugIns" / "PhoneScreenBroadcast.appex"
broadcast = plist(extension / "Info.plist")
for bundle, metadata in ((app, host), (extension, broadcast)):
    check((bundle / metadata["CFBundleExecutable"]).is_file(), "missing executable")
for key in ["CFBundleVersion", "CFBundleShortVersionString", "MinimumOSVersion"]:
    check(host[key] == broadcast[key], "extension does not match " + key)
bundle_id = host["CFBundleIdentifier"]
check(broadcast["CFBundleIdentifier"] == bundle_id + ".screen", "broadcast bundle ID")
check(broadcast["NSExtension"] == {
    "NSExtensionPointIdentifier": "com.apple.broadcast-services-upload",
    "NSExtensionPrincipalClass": "PhoneScreenBroadcast.SampleHandler",
    "RPBroadcastProcessMode": "RPBroadcastProcessModeSampleBuffer",
}, "ReplayKit sample-buffer settings")
check("audio" in host["UIBackgroundModes"], "background voice mode")
check("UIBackgroundModes" not in broadcast, "unexpected extension background mode")
check(host["PhoneScreenAccessGroup"].endswith(bundle_id + ".screen"), "Keychain extension group")
if (app / "embedded.mobileprovision").exists():
    check(host["PhoneScreenAccessGroup"].endswith("." + bundle_id + ".screen"),
          "missing signed App ID prefix")
entitlements = plist(Path(__file__).resolve().parents[1] / "Config/ScreenAccess.entitlements")
private_group = "$(AppIdentifierPrefix)$(PRODUCT_BUNDLE_IDENTIFIER)"
check(entitlements["keychain-access-groups"] == [private_group, private_group + ".screen"],
      "host credentials must still use the original private group")
print("PASS app and ReplayKit extension metadata, build", host["CFBundleVersion"])
