package com.ejoy.framework;

import android.content.Context;
import android.net.nsd.NsdManager;
import android.net.nsd.NsdServiceInfo;
import android.util.Log;
import java.net.*;
import java.util.*;

public final class LanDiscovery implements NsdManager.DiscoveryListener, NsdManager.RegistrationListener {
    private final NsdManager nsd;
    private final Map<String,String> rooms=new TreeMap<>();
    private final Map<String,NsdServiceInfo> pending=new LinkedHashMap<>();
    private boolean stopped, resolving, failed;
    private final boolean hosting;

    public LanDiscovery(Context context, String type, String name, int port) {
        nsd=(NsdManager)context.getSystemService(Context.NSD_SERVICE);
        hosting=port>0;
        if(nsd==null) { failed=true; return; }
        if(hosting) {
            NsdServiceInfo info=new NsdServiceInfo();
            info.setServiceName(name);
            info.setServiceType(type);
            info.setPort(port);
            nsd.registerService(info,NsdManager.PROTOCOL_DNS_SD,this);
        } else nsd.discoverServices(type,NsdManager.PROTOCOL_DNS_SD,this);
    }

    public synchronized void stop() {
        if(stopped || nsd==null) return;
        stopped=true;
        pending.clear();
        rooms.clear();
        stopLate();
    }
    public synchronized String snapshot() {
        return failed?"!":android.text.TextUtils.join("\n",rooms.values());
    }
    public synchronized void onServiceFound(NsdServiceInfo info) {
        String key=info.getServiceName();
        if(stopped || rooms.size()+pending.size()>=48 || rooms.containsKey(key) || pending.containsKey(key)) return;
        pending.put(key,info);
        next();
    }
    public synchronized void onServiceLost(NsdServiceInfo info) {
        rooms.remove(info.getServiceName());
        pending.remove(info.getServiceName());
    }
    // Earlier Android NSD versions allow only one outstanding resolve.
    private void next() {
        if(stopped || resolving || pending.isEmpty()) return;
        NsdServiceInfo source=pending.values().iterator().next();
        resolving=true;
        try {
            nsd.resolveService(source,new NsdManager.ResolveListener() {
                public void onResolveFailed(NsdServiceInfo info,int code) { finish(source,null); }
                public void onServiceResolved(NsdServiceInfo info) { finish(source,info); }
            });
        } catch(RuntimeException ex) { finish(source,null); }
    }
    private synchronized void finish(NsdServiceInfo source,NsdServiceInfo info) {
        resolving=false;
        String key=source.getServiceName();
        if(pending.get(key)==source) {
            pending.remove(key);
            if(info!=null && info.getHost() instanceof Inet4Address)
                rooms.put(key,key.replace('\t',' ').replace('\n',' ').replace('\r',' ')+"\t"+info.getHost().getHostAddress()+":"+info.getPort());
        }
        next();
    }
    private synchronized void fail(int error) { failed=true; Log.w("LanDiscovery","NSD error "+error); }
    public synchronized void onDiscoveryStarted(String s) { if (stopped) stopLate(); }
    public void onDiscoveryStopped(String s) {}
    public void onStartDiscoveryFailed(String s,int code) { fail(code); }
    public void onStopDiscoveryFailed(String s,int code) { fail(code); }
    public void onRegistrationFailed(NsdServiceInfo info,int code) { fail(code); }
    public void onUnregistrationFailed(NsdServiceInfo info,int code) { fail(code); }
    public synchronized void onServiceRegistered(NsdServiceInfo info) { if (stopped) stopLate(); }

    private void stopLate() {
        try {
            if (hosting) nsd.unregisterService(this);
            else nsd.stopServiceDiscovery(this);
        } catch (IllegalArgumentException ignored) {
            // Android may already have removed a failed registration.
        }
    }
    public void onServiceUnregistered(NsdServiceInfo info) {}
}
