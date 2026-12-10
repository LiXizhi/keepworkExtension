#!/bin/sh
set -eu
AI_PET_ROOT=$(CDPATH= cd -- "$(dirname "$0")/.." && pwd)
. "$AI_PET_ROOT/scripts/android-env.sh"
cd "$AI_PET_ROOT"
export PATH="$JAVA_HOME/bin:$HOME/.cargo/bin:$PATH"
if ! test -f .toolchains/dev-debug.keystore; then
  "$JAVA_HOME/bin/keytool" -genkeypair -keystore .toolchains/dev-debug.keystore -storepass android \
    -alias androiddebugkey -keypass android -dname 'CN=Android Debug,O=Android,C=US' -keyalg RSA -keysize 2048 -validity 10000
fi
.toolchains/gradle-8.11.1/bin/gradle -Pandroid=true :cloud:assembleDebug :cloud:lintDebug "$@"
