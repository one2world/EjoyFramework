#!/usr/bin/env bash
# Compile the production bridge against the SDK first. Only replace Context for
# the host-JVM test, where android.jar does not implement framework services.
set -euo pipefail
jar=${1:?Pass the path to a platform android.jar}
d=$(mktemp -d)
trap 'rm -rf "$d"' EXIT
mkdir -p "$d"/android/content "$d"/classes
cat >"$d"/android/content/Context.java <<'JAVA'
package android.content;
public class Context {
 public static final String NSD_SERVICE="servicediscovery";
 public Object getSystemService(String key) {return null;}
}
JAVA
cat >"$d"/NoNsd.java <<'JAVA'
import com.ejoy.framework.LanDiscovery;
public class NoNsd {
 public static void main(String[] args) {
  for (int port:new int[]{0,8000}) {
   LanDiscovery d=new LanDiscovery(new android.content.Context(),"_game._udp.","demo",port);
   if(!"!".equals(d.snapshot()))throw new AssertionError();
   d.stop();d.stop();
   System.out.println("unavailable NSD "+port+" PASS");
  }
 }
}
JAVA
src=Runtime/GamePlay.Unity/Netcode/Plugins/Android/LanDiscovery.java
javac -cp "$jar" -d "$d"/classes "$src"
javac -cp "$d/classes:$jar" -d "$d"/classes "$d"/android/content/Context.java "$d"/NoNsd.java
java -cp "$d/classes:$jar" NoNsd
