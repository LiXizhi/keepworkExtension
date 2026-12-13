package com.keepwork.mobile;

import android.net.Uri;
import java.util.Locale;
import java.util.regex.Pattern;

/** Destination filter shared by WebView navigation and resource requests. */
final class ChatSurface {
    private static final Pattern PRODUCT = Pattern.compile("paracraft|haqi|哈奇|帕拉卡", Pattern.CASE_INSENSITIVE);
    private static final Pattern ROUTE = Pattern.compile(
        "^(tool|toolId|openTool|skill|skillId|expert|package|app|url|link|src|redirect|target)$", Pattern.CASE_INSENSITIVE);

    static boolean blocked(Uri uri) {
        if (uri == null) return false;
        String host = uri.getHost();
        if (product(uri.getScheme()) || product(host)) return true;
        if (!uri.isHierarchical()) return false;
        String path = uri.getPath();
        // Chat boot registers packages via script modules from its release CDN.
        boolean packageModule = BuildConfig.CDN_HOST.equalsIgnoreCase(host) && path != null
                && path.startsWith("/apps/aichat/packages/") && path.toLowerCase(Locale.ROOT).endsWith(".js");
        if (!packageModule && product(path)) return true;
        if (blockedRoute(uri)) return true;
        String fragment = uri.getEncodedFragment();
        if (fragment == null) return false;
        Uri route = Uri.parse("https://route.invalid/" + (fragment.contains("?") || fragment.startsWith("/") ? fragment : "?" + fragment));
        return product(route.getPath()) || blockedRoute(route);
    }

    private static boolean blockedRoute(Uri uri) {
        for (String name : uri.getQueryParameterNames())
            if (ROUTE.matcher(name).matches())
                for (String value : uri.getQueryParameters(name)) if (product(value)) return true;
        return false;
    }

    private static boolean product(String value) {
        return value != null && PRODUCT.matcher(value).find();
    }
    private ChatSurface() { }
}
