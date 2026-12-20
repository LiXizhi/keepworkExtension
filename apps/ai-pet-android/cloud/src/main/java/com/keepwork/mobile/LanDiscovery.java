package com.keepwork.mobile;

import android.content.Context;
import android.net.nsd.NsdManager;
import android.net.nsd.NsdServiceInfo;
import android.net.wifi.WifiManager;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;
import android.util.Log;
import java.net.Inet4Address;
import java.net.InetAddress;
import java.nio.charset.StandardCharsets;
import java.util.ArrayDeque;
import java.util.ArrayList;
import java.util.Collections;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.Queue;

/**
 * Discovers Keepwork mobile-relay instances on the same Wi-Fi LAN via Android NsdManager (mDNS / Bonjour).
 * Only surfaces peers advertising a private RFC1918 IPv4 address and a valid 64-hex SHA-256 certificate pin.
 */
final class LanDiscovery {
    static final String SERVICE_TYPE = BuildConfig.MDNS_SERVICE_TYPE + ".";
    static final String LEGACY_SERVICE_TYPE = "_keepwork-relay._tcp.";
    private static final String TAG = "LanDiscovery";

    static final class DiscoveredMac {
        final String serviceName;
        final String deviceId;
        final String hostName;
        final String ip;
        final int port;
        final String certSha256;

        DiscoveredMac(String serviceName, String deviceId, String hostName,
                      String ip, int port, String certSha256) {
            this.serviceName = serviceName;
            this.deviceId = deviceId;
            this.hostName = hostName;
            this.ip = ip;
            this.port = port;
            this.certSha256 = certSha256;
        }

        String httpsUrl() {
            return "https://" + ip + ":" + port;
        }

        String shortPin() {
            if (certSha256 == null || certSha256.length() < 16) return "";
            return certSha256.substring(0, 8) + "…" + certSha256.substring(certSha256.length() - 6);
        }

        String key() {
            return (deviceId != null && !deviceId.isEmpty()) ? deviceId : (ip + ":" + port);
        }
    }

    interface Listener {
        void onHostsChanged(List<DiscoveredMac> hosts);
        void onStatus(String message);
    }

    private final Context appContext;
    private final Listener listener;
    private final Handler main = new Handler(Looper.getMainLooper());
    private final NsdManager nsdManager;
    // Each active DNS-SD service owns its endpoint. Device IDs deduplicate the UI only.
    private final Map<String, DiscoveredMac> endpointsByService = new LinkedHashMap<>();
    private final Queue<NsdServiceInfo> legacyResolveQueue = new ArrayDeque<>();
    private final Map<String, NsdManager.ServiceInfoCallback> api34Callbacks = new LinkedHashMap<>();

    private WifiManager.MulticastLock multicastLock;
    private final List<NsdManager.DiscoveryListener> discoveryListeners = new ArrayList<>();
    private volatile long scan;
    private volatile boolean started;
    private final Map<String, NsdServiceInfo> legacyFound = new LinkedHashMap<>();
    private boolean legacyResolving;

    LanDiscovery(Context context, Listener listener) {
        this.appContext = context.getApplicationContext();
        this.listener = listener;
        this.nsdManager = appContext.getSystemService(NsdManager.class);
    }

    void start() {
        if (started) return;
        long epoch = ++scan;
        if (nsdManager == null) {
            notifyStatus("当前设备不支持局域网自动发现");
            return;
        }
        started = true;
        acquireMulticastLock();
        notifyStatus("正在自动搜索同一 Wi-Fi 下的电脑…");

        List<String> types = new ArrayList<>();
        types.add(SERVICE_TYPE);
        if (!SERVICE_TYPE.equals(LEGACY_SERVICE_TYPE)) {
            types.add(LEGACY_SERVICE_TYPE);
        }

        int startedCount = 0;
        for (String svcType : types) {
            NsdManager.DiscoveryListener dl = new NsdManager.DiscoveryListener() {
                @Override public void onDiscoveryStarted(String regType) {
                    main.post(() -> {
                        if (epoch == scan && started && endpointsByService.isEmpty())
                            notifyStatus("正在自动搜索同一 Wi-Fi 下的电脑…");
                    });
                }

                @Override public void onServiceFound(NsdServiceInfo serviceInfo) {
                    if (!started || serviceInfo == null) return;
                    String type = serviceInfo.getServiceType();
                    if (type == null || (!type.contains(BuildConfig.MDNS_SERVICE_TYPE) && !type.contains("_keepwork-relay._tcp"))) {
                        return;
                    }
                    main.post(() -> { if (epoch == scan) handleServiceFound(serviceInfo); });
                }

                @Override public void onServiceLost(NsdServiceInfo serviceInfo) {
                    if (!started || serviceInfo == null) return;
                    String name = serviceInfo.getServiceName();
                    main.post(() -> { if (epoch == scan) handleServiceLost(name); });
                }

                @Override public void onDiscoveryStopped(String serviceType) {
                }

                @Override public void onStartDiscoveryFailed(String serviceType, int errorCode) {
                    Log.w(TAG, "NSD startDiscovery failed (" + serviceType + "): " + errorCode);
                    main.post(() -> {
                        if (epoch == scan && started && endpointsByService.isEmpty() && discoveryListeners.size() <= 1)
                            notifyStatus("局域网扫描启动失败（错误码 " + errorCode + "）");
                    });
                }

                @Override public void onStopDiscoveryFailed(String serviceType, int errorCode) {
                    Log.w(TAG, "NSD stopDiscovery failed: " + errorCode);
                }
            };
            try {
                nsdManager.discoverServices(svcType, NsdManager.PROTOCOL_DNS_SD, dl);
                discoveryListeners.add(dl);
                startedCount++;
            } catch (RuntimeException e) {
                Log.w(TAG, "Failed to start NSD discovery for " + svcType, e);
            }
        }
        if (startedCount == 0) {
            stop();
            notifyStatus("无法开启局域网发现，请确认已连接 Wi-Fi");
        }
    }

    void stop() {
        scan++;
        if (!started) return;
        started = false;
        endpointsByService.clear();
        legacyFound.clear();
        legacyResolveQueue.clear();
        legacyResolving = false;

        if (nsdManager != null && !discoveryListeners.isEmpty()) {
            for (NsdManager.DiscoveryListener dl : discoveryListeners) {
                try {
                    nsdManager.stopServiceDiscovery(dl);
                } catch (RuntimeException ignored) {
                }
            }
            discoveryListeners.clear();
        }
        if (Build.VERSION.SDK_INT >= 34 && nsdManager != null) {
            for (NsdManager.ServiceInfoCallback cb : api34Callbacks.values()) {
                try {
                    nsdManager.unregisterServiceInfoCallback(cb);
                } catch (RuntimeException ignored) {
                }
            }
            api34Callbacks.clear();
        }
        releaseMulticastLock();
    }

    private void acquireMulticastLock() {
        try {
            WifiManager wifi = appContext.getSystemService(WifiManager.class);
            if (wifi != null) {
                multicastLock = wifi.createMulticastLock("baifan-lan-discovery");
                multicastLock.setReferenceCounted(false);
                multicastLock.acquire();
            }
        } catch (RuntimeException e) {
            Log.w(TAG, "Unable to acquire Wi-Fi multicast lock", e);
        }
    }

    private void releaseMulticastLock() {
        if (multicastLock != null) {
            try {
                if (multicastLock.isHeld()) multicastLock.release();
            } catch (RuntimeException ignored) {
            }
            multicastLock = null;
        }
    }

    private void handleServiceFound(NsdServiceInfo info) {
        if (!started || nsdManager == null) return;
        if (Build.VERSION.SDK_INT >= 34) {
            registerApi34Resolver(info);
        } else {
            legacyFound.put(info.getServiceName(), info);
            legacyResolveQueue.add(info);
            drainLegacyResolveQueue();
        }
    }

    private void handleServiceLost(String serviceName) {
        if (!started || serviceName == null) return;
        legacyFound.remove(serviceName);
        if (Build.VERSION.SDK_INT >= 34) {
            NsdManager.ServiceInfoCallback cb = api34Callbacks.remove(serviceName);
            if (cb != null && nsdManager != null) {
                try {
                    nsdManager.unregisterServiceInfoCallback(cb);
                } catch (RuntimeException ignored) {
                }
            }
        }
        if (endpointsByService.remove(serviceName) != null) notifyHostsChanged();
    }

    private void registerApi34Resolver(NsdServiceInfo serviceInfo) {
        if (Build.VERSION.SDK_INT < 34 || !started) return;
        final long epoch = scan;
        String name = serviceInfo.getServiceName();
        if (name == null || api34Callbacks.containsKey(name)) return;
        NsdManager.ServiceInfoCallback cb = new NsdManager.ServiceInfoCallback() {
            private boolean current() {
                return started && scan == epoch && api34Callbacks.get(name) == this;
            }

            @Override public void onServiceInfoCallbackRegistrationFailed(int errorCode) {
                if (!current()) return;
                api34Callbacks.remove(name);
                Log.w(TAG, "ServiceInfoCallback registration failed for " + name + ": " + errorCode);
            }

            @Override public void onServiceUpdated(NsdServiceInfo updated) {
                if (!current() || updated == null) return;
                updateEndpoint(name, parseServiceInfoApi34(updated));
            }

            @Override public void onServiceLost() {
                if (current()) handleServiceLost(name);
            }

            @Override public void onServiceInfoCallbackUnregistered() {
            }
        };
        api34Callbacks.put(name, cb);
        try {
            // Android may enqueue callbacks after unregister returns. Keep the executor
            // alive and discard obsolete results on the same looper that owns the scan.
            nsdManager.registerServiceInfoCallback(serviceInfo, main::post, cb);
        } catch (RuntimeException e) {
            api34Callbacks.remove(name);
            Log.w(TAG, "registerServiceInfoCallback failed", e);
        }
    }

    @SuppressWarnings("deprecation")
    private void drainLegacyResolveQueue() {
        if (!started || legacyResolving || nsdManager == null) return;
        NsdServiceInfo next = legacyResolveQueue.poll();
        if (next == null) return;
        long epoch = scan;
        legacyResolving = true;
        try {
            nsdManager.resolveService(next, new NsdManager.ResolveListener() {
                @Override public void onResolveFailed(NsdServiceInfo serviceInfo, int errorCode) {
                    main.post(() -> {
                        if (epoch != scan) return;
                        legacyResolving = false;
                        drainLegacyResolveQueue();
                    });
                }

                @Override public void onServiceResolved(NsdServiceInfo resolved) {
                    DiscoveredMac mac = parseServiceInfoLegacy(resolved);
                    main.post(() -> {
                        if (epoch != scan) return;
                        legacyResolving = false;
                        if (legacyFound.get(next.getServiceName()) == next) updateEndpoint(next.getServiceName(), mac);
                        drainLegacyResolveQueue();
                    });
                }
            });
        } catch (RuntimeException e) {
            legacyResolving = false;
            drainLegacyResolveQueue();
        }
    }

    private DiscoveredMac parseServiceInfoApi34(NsdServiceInfo info) {
        if (Build.VERSION.SDK_INT < 34) return null;
        String ipv4 = pickPrivateIpv4(info.getHostAddresses());
        return buildDiscoveredMac(info, ipv4);
    }

    @SuppressWarnings("deprecation")
    private DiscoveredMac parseServiceInfoLegacy(NsdServiceInfo info) {
        InetAddress host = info.getHost();
        List<InetAddress> one = host != null ? Collections.singletonList(host) : Collections.emptyList();
        return buildDiscoveredMac(info, pickPrivateIpv4(one));
    }

    private static DiscoveredMac buildDiscoveredMac(NsdServiceInfo info, String ipv4) {
        if (info == null || ipv4 == null) return null;
        int port = info.getPort();
        if (port <= 0 || port > 65535) return null;
        Map<String, byte[]> attrs = info.getAttributes();
        String certSha256 = RelayStore.normalizeSha256(txtString(attrs, "cert"));
        if (certSha256.isEmpty()) return null; // Never surface unpinned LAN endpoints.
        String deviceId = txtString(attrs, "id");
        String hostName = txtString(attrs, "host");
        String serviceName = info.getServiceName() == null ? "" : info.getServiceName();
        if (hostName.isEmpty()) hostName = serviceName.isEmpty() ? ipv4 : serviceName;
        return new DiscoveredMac(serviceName, deviceId, hostName, ipv4, port, certSha256);
    }

    private static String txtString(Map<String, byte[]> attrs, String key) {
        if (attrs == null) return "";
        byte[] raw = attrs.get(key);
        if (raw == null) return "";
        return new String(raw, StandardCharsets.UTF_8).trim();
    }

    private static String pickPrivateIpv4(List<InetAddress> addrs) {
        if (addrs == null) return null;
        for (InetAddress addr : addrs) {
            if (addr instanceof Inet4Address) {
                String ip = addr.getHostAddress();
                if (isPrivateLanIpv4(ip)) return ip;
            }
        }
        return null;
    }

    static boolean isPrivateLanIpv4(String ip) {
        if (ip == null || ip.isEmpty()) return false;
        String[] parts = ip.split("\\.");
        if (parts.length != 4) return false;
        try {
            int a = Integer.parseInt(parts[0]);
            int b = Integer.parseInt(parts[1]);
            int c = Integer.parseInt(parts[2]);
            int d = Integer.parseInt(parts[3]);
            if (a < 0 || a > 255 || b < 0 || b > 255 || c < 0 || c > 255 || d < 0 || d > 255) return false;
            if (a == 10) return true;
            if (a == 172 && b >= 16 && b <= 31) return true;
            return a == 192 && b == 168;
        } catch (NumberFormatException e) {
            return false;
        }
    }

    private void updateEndpoint(String service, DiscoveredMac mac) {
        if (!started || service == null) return;
        // Prefer the latest announcement. A lost service may still have a live sibling.
        DiscoveredMac previous = endpointsByService.remove(service);
        if (mac != null && service.equals(mac.serviceName)) endpointsByService.put(service, mac);
        if (previous != null || mac != null) notifyHostsChanged();
    }

    private void notifyHostsChanged() {
        if (listener == null) return;
        long epoch = scan;
        Map<String, DiscoveredMac> devices = new LinkedHashMap<>();
        for (DiscoveredMac endpoint : endpointsByService.values()) devices.put(endpoint.key(), endpoint);
        List<DiscoveredMac> snapshot = Collections.unmodifiableList(new ArrayList<>(devices.values()));
        main.post(() -> {
            if (!started || scan != epoch) return;
            listener.onHostsChanged(snapshot);
            if (!started || scan != epoch) return;
            listener.onStatus(snapshot.isEmpty()
                    ? "正在自动搜索同一 Wi-Fi 下的电脑…"
                    : ("发现 " + snapshot.size() + " 台同一 Wi-Fi 下的电脑，请选择要连接哪一台："));
        });
    }

    private void notifyStatus(String msg) {
        if (listener == null) return;
        long epoch = scan;
        main.post(() -> { if (epoch == scan) listener.onStatus(msg); });
    }
}
