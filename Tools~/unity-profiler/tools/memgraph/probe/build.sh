#!/bin/bash
set -eu
cd "$(dirname "$0")"
root="${ANDROID_PLAYER:-/Applications/Unity/Hub/Editor/6000.6.5f1/PlaybackEngines/AndroidPlayer}"
export JAVA_HOME="$root/OpenJDK"
export PATH="$JAVA_HOME/bin:$root/SDK/build-tools/36.0.0:$PATH"
jar="$root/SDK/platforms/android-34/android.jar"
out=$(mktemp -d /tmp/up-probe.XXXXXX)
mkdir -p "$out/classes" "$out/lib/arm64-v8a"
"$root"/NDK/toolchains/llvm/prebuilt/*/bin/aarch64-linux-android26-clang -shared -fPIC -Wl,-z,max-page-size=16384 heap.c -o "$out/lib/arm64-v8a/libprobe.so"
javac -source 8 -target 8 -bootclasspath "$jar" -d "$out/classes" Probe.java
d8 --min-api 26 --lib "$jar" --output "$out" "$out"/classes/dev/unityprofiler/probe/*.class
aapt2 link -I "$jar" --manifest AndroidManifest.xml -o "$out/raw.apk"
cd "$out"
zip -q raw.apk classes.dex lib/arm64-v8a/libprobe.so
zipalign -f 4 raw.apk aligned.apk
keytool -genkeypair -keystore local.jks -alias test -storepass android -keypass android -keyalg RSA -dname CN=LocalProbe -validity 30
apksigner sign --ks local.jks --ks-pass pass:android --out probe.apk aligned.apk
apksigner verify probe.apk
echo "$out/probe.apk"
