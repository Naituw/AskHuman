#!/usr/bin/env bash
set -euo pipefail

# Build, sign, verify, and checksum a release Direct APK for GitHub Releases.
# Required env:
#   VERSION
#   OUTPUT_DIR
#   ANDROID_KEYSTORE_BASE64
#   ANDROID_KEYSTORE_PASSWORD
#   ANDROID_KEY_ALIAS
#   ANDROID_KEY_PASSWORD
#   ANDROID_SIGNING_CERT_SHA256          64-char hex cert digest to pin
# Optional env:
#   ANDROID_GOOGLE_SERVICES_JSON_BASE64  optional Firebase config for FCM support

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ANDROID_DIR="$ROOT_DIR/android"
GOOGLE_SERVICES_PATH="$ANDROID_DIR/app/google-services.json"

for var in VERSION OUTPUT_DIR ANDROID_KEYSTORE_BASE64 ANDROID_KEYSTORE_PASSWORD ANDROID_KEY_ALIAS ANDROID_KEY_PASSWORD ANDROID_SIGNING_CERT_SHA256; do
  if [ -z "${!var:-}" ]; then
    echo "::error::missing required environment variable: $var" >&2
    exit 1
  fi
done

if ! [[ "$VERSION" =~ ^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(\.([1-9][0-9]*))?(-[0-9A-Za-z.]+)?$ ]]; then
  echo "::error::invalid Android VERSION '$VERSION'; expected canonical X.Y.Z or X.Y.Z.P" >&2
  exit 1
fi

MAJOR="${BASH_REMATCH[1]}"
MINOR="${BASH_REMATCH[2]}"
PATCH="${BASH_REMATCH[3]}"
ANDROID_PATCH="${BASH_REMATCH[5]:-0}"
if (( 10#$MAJOR > 209 || 10#$MINOR > 99 || 10#$PATCH > 99 || 10#$ANDROID_PATCH > 999 )); then
  echo "::error::Android VERSION '$VERSION' exceeds versionCode bounds (major<=209, minor<=99, patch<=99, hotfix<=999)" >&2
  exit 1
fi
EXPECTED_VERSION_CODE=$(( 10#$MAJOR * 10000000 + 10#$MINOR * 100000 + 10#$PATCH * 1000 + 10#$ANDROID_PATCH ))

EXPECTED_CERT_SHA256="$(printf '%s' "$ANDROID_SIGNING_CERT_SHA256" | tr '[:upper:]' '[:lower:]' | tr -d '[:space:]')"
if ! [[ "$EXPECTED_CERT_SHA256" =~ ^[0-9a-f]{64}$ ]]; then
  echo "::error::ANDROID_SIGNING_CERT_SHA256 must be a 64-character hex SHA-256 digest" >&2
  exit 1
fi

umask 077
KEYSTORE_PATH="$(mktemp "${RUNNER_TEMP:-/tmp}/askhuman-android-keystore.XXXXXX.p12")"
CREATED_GOOGLE_SERVICES=0

cleanup() {
  rm -f "$KEYSTORE_PATH"
  if [ "$CREATED_GOOGLE_SERVICES" = "1" ]; then
    rm -f "$GOOGLE_SERVICES_PATH"
  fi
}
trap cleanup EXIT

printf '%s' "$ANDROID_KEYSTORE_BASE64" | base64 --decode > "$KEYSTORE_PATH"
chmod 600 "$KEYSTORE_PATH"

if [ -n "${ANDROID_GOOGLE_SERVICES_JSON_BASE64:-}" ]; then
  if [ ! -f "$GOOGLE_SERVICES_PATH" ]; then
    CREATED_GOOGLE_SERVICES=1
    printf '%s' "$ANDROID_GOOGLE_SERVICES_JSON_BASE64" | base64 --decode > "$GOOGLE_SERVICES_PATH"
    chmod 600 "$GOOGLE_SERVICES_PATH"
  fi
fi

SDK_ROOT="${ANDROID_HOME:-${ANDROID_SDK_ROOT:-}}"
if [ -n "$SDK_ROOT" ] && [ -x "$SDK_ROOT/cmdline-tools/latest/bin/sdkmanager" ]; then
  yes | "$SDK_ROOT/cmdline-tools/latest/bin/sdkmanager" --licenses >/dev/null 2>&1 || true
fi

(
  cd "$ANDROID_DIR"
  ASKHUMAN_REQUIRE_RELEASE_SIGNING=1 \
  ASKHUMAN_ANDROID_VERSION_NAME="$VERSION" \
  ASKHUMAN_RELEASE_STORE_FILE="$KEYSTORE_PATH" \
  ASKHUMAN_RELEASE_STORE_PASSWORD="$ANDROID_KEYSTORE_PASSWORD" \
  ASKHUMAN_RELEASE_KEY_ALIAS="$ANDROID_KEY_ALIAS" \
  ASKHUMAN_RELEASE_KEY_PASSWORD="$ANDROID_KEY_PASSWORD" \
  ./gradlew --no-daemon --max-workers=4 \
    testDirectDebugUnitTest \
    :app:verifyPlayManifest \
    :app:assembleDirectRelease
)

APK_SRC="$ANDROID_DIR/app/build/outputs/apk/direct/release/app-direct-release.apk"
if [ ! -f "$APK_SRC" ]; then
  echo "::error::expected release APK not found at $APK_SRC" >&2
  exit 1
fi

find_build_tool() {
  local tool="$1"
  if [ -n "$SDK_ROOT" ] && [ -d "$SDK_ROOT/build-tools" ]; then
    local ver
    while IFS= read -r ver; do
      if [ -n "$ver" ] && [ -x "$SDK_ROOT/build-tools/$ver/$tool" ]; then
        printf '%s\n' "$SDK_ROOT/build-tools/$ver/$tool"
        return 0
      fi
    done < <(ls -1 "$SDK_ROOT/build-tools" | sort -Vr)
  fi
  command -v "$tool" || return 1
}

APKSIGNER="$(find_build_tool apksigner)"
AAPT2="$(find_build_tool aapt2)"

# Keep certificate details out of public workflow logs; verify signature and pinned SHA-256 digest silently.
SIGN_OUTPUT="$("$APKSIGNER" verify --verbose --print-certs "$APK_SRC" 2>&1)"
ACTUAL_SHA256="$(SIGN_OUTPUT="$SIGN_OUTPUT" python3 - <<'PY'
import os, re, sys

text = os.environ.get("SIGN_OUTPUT", "")
patterns = [
    r"Signer\s+#1\s+certificate\s+SHA-?256\s+digest:\s*([0-9a-fA-F]{64})",
    r"Signer\s*\([^)]*\)\s+certificate\s+SHA-?256\s+digest:\s*([0-9a-fA-F]{64})",
    r"certificate\s+SHA-?256\s+digest:\s*([0-9a-fA-F]{64})",
]
for pat in patterns:
    m = re.search(pat, text, re.IGNORECASE)
    if m:
        print(m.group(1).lower())
        sys.exit(0)

sanitized = []
for line in text.splitlines():
    line = re.sub(r"(DN:).*", r"\1 <REDACTED>", line)
    line = re.sub(r"[0-9a-fA-F]{16,}", "<HEX>", line)
    sanitized.append(line)
sys.stderr.write("apksigner sanitized output:\n" + "\n".join(sanitized) + "\n")
sys.exit(1)
PY
)" || {
  echo "::error::failed to parse Signer #1 SHA-256 digest from apksigner output" >&2
  exit 1
}

if [ "$ACTUAL_SHA256" != "$EXPECTED_CERT_SHA256" ]; then
  echo "::error::APK signing certificate SHA-256 mismatch" >&2
  exit 1
fi
echo "Verified APK signature and pinned signing certificate digest."

# Consume the full stream with sed so pipefail does not trigger SIGPIPE (141) from early pipe closure.
BADGING="$("$AAPT2" dump badging "$APK_SRC" | sed -n '1,5p')"
echo "$BADGING"
printf '%s\n' "$BADGING" | grep -q "name='com.naituw.humaninloop.android'" \
  || { echo "::error::unexpected Android applicationId in APK badging" >&2; exit 1; }
printf '%s\n' "$BADGING" | grep -q "versionName='$VERSION'" \
  || { echo "::error::unexpected versionName in APK badging (want $VERSION)" >&2; exit 1; }
printf '%s\n' "$BADGING" | grep -q "versionCode='$EXPECTED_VERSION_CODE'" \
  || { echo "::error::unexpected versionCode in APK badging (want $EXPECTED_VERSION_CODE)" >&2; exit 1; }

mkdir -p "$OUTPUT_DIR"
APK_NAME="AskHuman-android-v${VERSION}.apk"
APK_DEST="$OUTPUT_DIR/$APK_NAME"
cp "$APK_SRC" "$APK_DEST"
chmod 644 "$APK_DEST"

if command -v sha256sum >/dev/null 2>&1; then
  (cd "$OUTPUT_DIR" && sha256sum "$APK_NAME" > "${APK_NAME}.sha256")
else
  (cd "$OUTPUT_DIR" && shasum -a 256 "$APK_NAME" > "${APK_NAME}.sha256")
fi
chmod 644 "${APK_DEST}.sha256"

echo "Prepared release APK and checksum:"
ls -la "$APK_DEST" "${APK_DEST}.sha256"
cat "${APK_DEST}.sha256"
