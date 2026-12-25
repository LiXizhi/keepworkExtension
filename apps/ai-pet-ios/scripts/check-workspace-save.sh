#!/bin/bash
# Runs only the product save method. No UIKit, simulator, FFI, user documents or Rust.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
sourceFile="${1:-$here/../App/ExtensionWorkspace.swift}"
[[ -r "$sourceFile" ]] || { echo 'Pass the path to App/ExtensionWorkspace.swift' >&2; exit 2; }
scratch="$(mktemp -d "${TMPDIR:-/tmp}/kw-workspace-save.XXXXXXXX")"
trap 'rm -rf "$scratch"' EXIT
export TMPDIR="$scratch/"
# Preserve the declaration and body verbatim. Fail closed on a missing/ambiguous signature.
awk '
  /^    func save\(name: String, content: String, original: String\?\) throws \{$/ { active=1; found++ }
  active { print }
  active && /^    }$/ { active=0; closed++ }
  END { if (found != 1 || closed != 1 || active) exit 2 }
' "$sourceFile" > "$scratch/method.txt" || { echo 'Expected exactly one ExtensionRPC.save method' >&2; exit 2; }
printf 'save SHA256 %s\n' "$(shasum -a 256 "$scratch/method.txt" | cut -d' ' -f1)"
{
    echo 'import Foundation'
    echo 'import CryptoKit'
    echo 'extension FakeRPC {'
    cat "$scratch/method.txt"
    echo '}'
} > "$scratch/Extracted.swift"
swiftc -swift-version 6 -parse-as-library -module-cache-path "$scratch/modules" \
    "$here/WorkspaceSaveCheck.swift" "$scratch/Extracted.swift" -o "$scratch/check"
"$scratch/check"
