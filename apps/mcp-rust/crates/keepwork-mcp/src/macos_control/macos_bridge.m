// Native macOS bridge for keepwork-mcp: TCC checks, ScreenCaptureKit/CGDisplay
// in-memory JPEG capture, NSWorkspace app control, AXUIElement semantic tree,
// CGEvent input + clipboard-preserving Unicode paste, and non-activating banner.
// Compiled ONLY on target_os = "macos".

#import <Cocoa/Cocoa.h>
#import <ApplicationServices/ApplicationServices.h>
#import <CoreGraphics/CoreGraphics.h>
#import <ImageIO/ImageIO.h>
#import <ScreenCaptureKit/ScreenCaptureKit.h>
#import <dlfcn.h>
#import <stdint.h>
#import <stdlib.h>
#import <string.h>

static NSPanel *g_control_banner = nil;
static NSTextField *g_banner_label = nil;

static char *serialize_json_obj(id obj) {
    if (!obj || ![NSJSONSerialization isValidJSONObject:obj]) return NULL;
    NSError *err = nil;
    NSData *data = [NSJSONSerialization dataWithJSONObject:obj options:0 error:&err];
    if (err || !data) return NULL;
    char *out = (char *)malloc(data.length + 1);
    if (!out) return NULL;
    memcpy(out, data.bytes, data.length);
    out[data.length] = '\0';
    return out;
}

void kw_mac_free_str(char *ptr) {
    if (ptr) free(ptr);
}

void kw_mac_tcc_status(int *screen_recording, int *accessibility) {
    @autoreleasepool {
        if (screen_recording) {
            *screen_recording = CGPreflightScreenCaptureAccess() ? 1 : 0;
        }
        if (accessibility) {
            *accessibility = AXIsProcessTrusted() ? 1 : 0;
        }
    }
}

int kw_mac_check_escape_or_corner(void) {
    @autoreleasepool {
        // Keycode 53 is Escape on macOS HID keyboard.
        if (CGEventSourceKeyState(kCGEventSourceStateHIDSystemState, (CGKeyCode)53)) {
            return 1;
        }
        CGEventRef ev = CGEventCreate(NULL);
        if (ev) {
            CGPoint pt = CGEventGetLocation(ev);
            CFRelease(ev);
            if (pt.x <= 2.0 && pt.y <= 2.0 && pt.x >= -1.0 && pt.y >= -1.0) {
                return 2;
            }
        }
        return 0;
    }
}

static NSData *encode_scaled_jpeg(CGImageRef image, size_t target_w, size_t target_h, float initial_quality, size_t cap) {
    CGColorSpaceRef color = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
    CGContextRef ctx = CGBitmapContextCreate(NULL, target_w, target_h, 8, 0, color, (CGBitmapInfo)kCGImageAlphaNoneSkipLast);
    CGColorSpaceRelease(color);
    if (!ctx) return nil;
    CGContextSetInterpolationQuality(ctx, kCGInterpolationHigh);
    CGContextDrawImage(ctx, CGRectMake(0, 0, target_w, target_h), image);
    CGImageRef scaled = CGBitmapContextCreateImage(ctx);
    CGContextRelease(ctx);
    if (!scaled) return nil;

    NSArray<NSNumber *> *qualities = @[
        @(initial_quality > 0.1f && initial_quality <= 0.95f ? initial_quality : 0.72f),
        @0.55f,
        @0.38f,
        @0.25f
    ];
    NSData *result = nil;
    for (NSNumber *q in qualities) {
        NSMutableData *bytes = [NSMutableData data];
        CGImageDestinationRef dest = CGImageDestinationCreateWithData(
            (__bridge CFMutableDataRef)bytes, CFSTR("public.jpeg"), 1, NULL);
        if (!dest) break;
        CGImageDestinationAddImage(
            dest,
            scaled,
            (__bridge CFDictionaryRef)@{(__bridge NSString *)kCGImageDestinationLossyCompressionQuality: q}
        );
        BOOL ok = CGImageDestinationFinalize(dest);
        CFRelease(dest);
        if (ok && bytes.length > 0 && bytes.length <= cap) {
            result = bytes;
            break;
        }
    }
    CGImageRelease(scaled);
    return result;
}

int kw_mac_capture_primary_jpeg(
    uint32_t max_width,
    float quality,
    uint8_t *out,
    size_t capacity,
    size_t *out_len,
    uint32_t *out_w,
    uint32_t *out_h,
    uint32_t *logical_w,
    uint32_t *logical_h
) {
    @autoreleasepool {
        if (!out || capacity == 0 || !out_len || !out_w || !out_h || !logical_w || !logical_h) {
            return -1;
        }
        if (!CGPreflightScreenCaptureAccess()) {
            return 1; // Screen Recording TCC permission missing.
        }
        CGDirectDisplayID mainDisplay = CGMainDisplayID();
        CGRect bounds = CGDisplayBounds(mainDisplay);
        size_t lw = (size_t)CGRectGetWidth(bounds);
        size_t lh = (size_t)CGRectGetHeight(bounds);
        if (lw == 0 || lh == 0 || lw > 32767 || lh > 32767) return 2;

        size_t tw = lw;
        size_t th = lh;
        if (max_width > 0 && tw > max_width) {
            th = (size_t)llround(((double)lh * (double)max_width) / (double)lw);
            tw = max_width;
            if (th == 0) th = 1;
        }

        __block id captured = nil;
        if (@available(macOS 14.0, *)) {
            dispatch_semaphore_t done = dispatch_semaphore_create(0);
            [SCShareableContent getShareableContentExcludingDesktopWindows:NO
                                                      onScreenWindowsOnly:YES
                                                        completionHandler:^(SCShareableContent *content, NSError *error) {
                SCDisplay *primary = nil;
                for (SCDisplay *d in content.displays) {
                    if (d.displayID == mainDisplay) { primary = d; break; }
                }
                if (error || !primary) {
                    dispatch_semaphore_signal(done);
                    return;
                }
                SCContentFilter *filter = [[SCContentFilter alloc] initWithDisplay:primary excludingWindows:@[]];
                SCStreamConfiguration *cfg = [[SCStreamConfiguration alloc] init];
                cfg.width = tw;
                cfg.height = th;
                cfg.showsCursor = YES;
                [SCScreenshotManager captureImageWithFilter:filter
                                              configuration:cfg
                                          completionHandler:^(CGImageRef img, NSError *capErr) {
                    if (!capErr && img) captured = CFBridgingRelease(CGImageRetain(img));
                    dispatch_semaphore_signal(done);
                }];
            }];
            if (dispatch_semaphore_wait(done, dispatch_time(DISPATCH_TIME_NOW, 12 * NSEC_PER_SEC))) {
                return 3; // Capture timed out.
            }
        } else {
            CGImageRef (*copyDisplay)(CGDirectDisplayID) = dlsym(RTLD_DEFAULT, "CGDisplayCreateImage");
            if (copyDisplay) captured = CFBridgingRelease(copyDisplay(mainDisplay));
        }
        if (!captured) return 4;

        NSData *jpeg = encode_scaled_jpeg((__bridge CGImageRef)captured, tw, th, quality, capacity);
        if (!jpeg || jpeg.length == 0 || jpeg.length > capacity) return 5;
        memcpy(out, jpeg.bytes, jpeg.length);
        *out_len = jpeg.length;
        *out_w = (uint32_t)tw;
        *out_h = (uint32_t)th;
        *logical_w = (uint32_t)lw;
        *logical_h = (uint32_t)lh;
        return 0;
    }
}

char *kw_mac_list_running_apps_json(void) {
    @autoreleasepool {
        NSMutableArray *list = [NSMutableArray array];
        NSArray<NSRunningApplication *> *apps = [[NSWorkspace sharedWorkspace] runningApplications];
        for (NSRunningApplication *app in apps) {
            if (app.activationPolicy != NSApplicationActivationPolicyRegular) continue;
            [list addObject:@{
                @"bundleId": app.bundleIdentifier ?: @"",
                @"name": app.localizedName ?: @"",
                @"pid": @(app.processIdentifier),
                @"active": @(app.isActive),
                @"hidden": @(app.isHidden),
            }];
        }
        return serialize_json_obj(list);
    }
}

char *kw_mac_frontmost_app_json(void) {
    @autoreleasepool {
        NSRunningApplication *app = [[NSWorkspace sharedWorkspace] frontmostApplication];
        if (!app) return serialize_json_obj(@{@"bundleId": @"", @"name": @"", @"pid": @0});
        return serialize_json_obj(@{
            @"bundleId": app.bundleIdentifier ?: @"",
            @"name": app.localizedName ?: @"",
            @"pid": @(app.processIdentifier),
        });
    }
}

int kw_mac_focus_or_open_app(const char *query_utf8, int allow_launch) {
    @autoreleasepool {
        if (!query_utf8 || query_utf8[0] == '\0') return -1;
        NSString *query = [NSString stringWithUTF8String:query_utf8];
        if (!query || query.length == 0) return -1;
        NSString *lower = [query lowercaseString];

        NSArray<NSRunningApplication *> *apps = [[NSWorkspace sharedWorkspace] runningApplications];
        for (NSRunningApplication *app in apps) {
            NSString *bid = [app.bundleIdentifier lowercaseString] ?: @"";
            NSString *name = [app.localizedName lowercaseString] ?: @"";
            if ([bid isEqualToString:lower] || [name isEqualToString:lower]) {
                BOOL ok = [app activateWithOptions:NSApplicationActivateAllWindows | NSApplicationActivateIgnoringOtherApps];
                return ok ? (int)app.processIdentifier : -2;
            }
        }
        if (!allow_launch) return 0;

        NSWorkspace *ws = [NSWorkspace sharedWorkspace];
        NSURL *appURL = [ws URLForApplicationWithBundleIdentifier:query];
        if (appURL) {
            dispatch_semaphore_t done = dispatch_semaphore_create(0);
            __block int pid = -3;
            NSWorkspaceOpenConfiguration *cfg = [NSWorkspaceOpenConfiguration configuration];
            cfg.activates = YES;
            [ws openApplicationAtURL:appURL configuration:cfg completionHandler:^(NSRunningApplication *app, NSError *err) {
                if (!err && app) pid = (int)app.processIdentifier;
                dispatch_semaphore_signal(done);
            }];
            dispatch_semaphore_wait(done, dispatch_time(DISPATCH_TIME_NOW, 8 * NSEC_PER_SEC));
            return pid;
        }
        return -4; // Caller falls back to `/usr/bin/open -a` for localized names.
    }
}

static NSString *ax_copy_string(AXUIElementRef el, CFStringRef attr) {
    CFTypeRef val = NULL;
    if (AXUIElementCopyAttributeValue(el, attr, &val) != kAXErrorSuccess || !val) return nil;
    NSString *out = nil;
    if (CFGetTypeID(val) == CFStringGetTypeID()) {
        out = [(__bridge NSString *)val copy];
    }
    CFRelease(val);
    return out;
}

static BOOL ax_copy_bool(AXUIElementRef el, CFStringRef attr, BOOL fallback) {
    CFTypeRef val = NULL;
    if (AXUIElementCopyAttributeValue(el, attr, &val) != kAXErrorSuccess || !val) return fallback;
    BOOL out = fallback;
    if (CFGetTypeID(val) == CFBooleanGetTypeID()) {
        out = CFBooleanGetValue((CFBooleanRef)val) ? YES : NO;
    }
    CFRelease(val);
    return out;
}

static BOOL ax_copy_frame(AXUIElementRef el, CGRect *outRect) {
    CFTypeRef posRef = NULL, sizeRef = NULL;
    CGPoint pt = CGPointZero;
    CGSize sz = CGSizeZero;
    BOOL ok = NO;
    if (AXUIElementCopyAttributeValue(el, kAXPositionAttribute, &posRef) == kAXErrorSuccess && posRef) {
        if (CFGetTypeID(posRef) == AXValueGetTypeID() && AXValueGetValue((AXValueRef)posRef, kAXValueCGPointType, &pt)) {
            if (AXUIElementCopyAttributeValue(el, kAXSizeAttribute, &sizeRef) == kAXErrorSuccess && sizeRef) {
                if (CFGetTypeID(sizeRef) == AXValueGetTypeID() && AXValueGetValue((AXValueRef)sizeRef, kAXValueCGSizeType, &sz)) {
                    *outRect = CGRectMake(pt.x, pt.y, sz.width, sz.height);
                    ok = YES;
                }
                CFRelease(sizeRef);
            }
        }
        CFRelease(posRef);
    }
    return ok;
}

static BOOL ax_is_secure_element(NSString *role, NSString *subrole) {
    if (subrole && [subrole isEqualToString:(NSString *)kAXSecureTextFieldSubrole]) return YES;
    if (role && [[role lowercaseString] containsString:@"secure"]) return YES;
    if (subrole && [[subrole lowercaseString] containsString:@"secure"]) return YES;
    return NO;
}

static void ax_collect_node(
    AXUIElementRef el,
    NSString *pathId,
    int depth,
    int maxDepth,
    int maxNodes,
    NSMutableArray *outNodes
) {
    if (!el || depth > maxDepth || (int)outNodes.count >= maxNodes) return;

    NSString *role = ax_copy_string(el, kAXRoleAttribute) ?: @"";
    NSString *subrole = ax_copy_string(el, kAXSubroleAttribute) ?: @"";
    NSString *title = ax_copy_string(el, kAXTitleAttribute) ?: @"";
    NSString *desc = ax_copy_string(el, kAXDescriptionAttribute) ?: @"";
    BOOL enabled = ax_copy_bool(el, kAXEnabledAttribute, YES);
    BOOL focused = ax_copy_bool(el, kAXFocusedAttribute, NO);
    BOOL isSecure = ax_is_secure_element(role, subrole);

    NSString *valueStr = @"";
    if (!isSecure) {
        NSString *rawVal = ax_copy_string(el, kAXValueAttribute);
        if (rawVal.length > 0) {
            valueStr = rawVal.length > 160 ? [rawVal substringToIndex:160] : rawVal;
        }
    }

    CGRect frame = CGRectZero;
    BOOL hasFrame = ax_copy_frame(el, &frame);

    CFArrayRef actionsRef = NULL;
    NSMutableArray *actions = [NSMutableArray array];
    if (AXUIElementCopyActionNames(el, &actionsRef) == kAXErrorSuccess && actionsRef) {
        NSArray *arr = (__bridge NSArray *)actionsRef;
        for (id a in arr) {
            if ([a isKindOfClass:[NSString class]]) [actions addObject:a];
        }
        CFRelease(actionsRef);
    }

    BOOL interesting = title.length > 0 || desc.length > 0 || valueStr.length > 0 || actions.count > 0 || focused || depth == 0;
    if (interesting) {
        NSMutableDictionary *node = [NSMutableDictionary dictionary];
        node[@"id"] = pathId;
        node[@"role"] = role;
        if (subrole.length > 0) node[@"subrole"] = subrole;
        if (title.length > 0) node[@"title"] = title.length > 120 ? [title substringToIndex:120] : title;
        if (desc.length > 0) node[@"description"] = desc.length > 120 ? [desc substringToIndex:120] : desc;
        if (isSecure) {
            node[@"redacted"] = @YES;
        } else if (valueStr.length > 0) {
            node[@"value"] = valueStr;
        }
        node[@"enabled"] = @(enabled);
        if (focused) node[@"focused"] = @YES;
        if (hasFrame) {
            node[@"frame"] = @[@((int)llround(frame.origin.x)), @((int)llround(frame.origin.y)),
                               @((int)llround(frame.size.width)), @((int)llround(frame.size.height))];
        }
        if (actions.count > 0) node[@"actions"] = actions;
        [outNodes addObject:node];
    }

    if (depth >= maxDepth || (int)outNodes.count >= maxNodes) return;

    CFTypeRef childrenRef = NULL;
    if (AXUIElementCopyAttributeValue(el, kAXChildrenAttribute, &childrenRef) == kAXErrorSuccess && childrenRef) {
        if (CFGetTypeID(childrenRef) == CFArrayGetTypeID()) {
            CFIndex count = CFArrayGetCount((CFArrayRef)childrenRef);
            CFIndex capped = count > 80 ? 80 : count;
            for (CFIndex i = 0; i < capped && (int)outNodes.count < maxNodes; i++) {
                AXUIElementRef child = (AXUIElementRef)CFArrayGetValueAtIndex((CFArrayRef)childrenRef, i);
                NSString *childPath = [NSString stringWithFormat:@"%@.%ld", pathId, (long)i];
                ax_collect_node(child, childPath, depth + 1, maxDepth, maxNodes, outNodes);
            }
        }
        CFRelease(childrenRef);
    }
}

static AXUIElementRef ax_copy_focused_window(int pid) {
    pid_t targetPid = pid > 0 ? (pid_t)pid : [[[NSWorkspace sharedWorkspace] frontmostApplication] processIdentifier];
    if (targetPid <= 0) return NULL;
    AXUIElementRef appEl = AXUIElementCreateApplication(targetPid);
    if (!appEl) return NULL;
    CFTypeRef winRef = NULL;
    AXError err = AXUIElementCopyAttributeValue(appEl, kAXFocusedWindowAttribute, &winRef);
    if (err != kAXErrorSuccess || !winRef) {
        err = AXUIElementCopyAttributeValue(appEl, kAXMainWindowAttribute, &winRef);
    }
    CFRelease(appEl);
    if (err != kAXErrorSuccess || !winRef) return NULL;
    return (AXUIElementRef)winRef;
}

char *kw_mac_ax_snapshot_json(int pid, int max_depth, int max_nodes) {
    @autoreleasepool {
        if (!AXIsProcessTrusted()) return NULL;
        AXUIElementRef win = ax_copy_focused_window(pid);
        if (!win) return NULL;
        int depth = max_depth > 0 && max_depth <= 8 ? max_depth : 5;
        int cap = max_nodes > 0 && max_nodes <= 300 ? max_nodes : 120;
        NSMutableArray *nodes = [NSMutableArray array];
        ax_collect_node(win, @"0", 0, depth, cap, nodes);
        NSString *winTitle = ax_copy_string(win, kAXTitleAttribute) ?: @"";
        CFRelease(win);
        NSRunningApplication *app = pid > 0
            ? [NSRunningApplication runningApplicationWithProcessIdentifier:(pid_t)pid]
            : [[NSWorkspace sharedWorkspace] frontmostApplication];
        NSDictionary *payload = @{
            @"pid": @(app ? app.processIdentifier : pid),
            @"appName": app.localizedName ?: @"",
            @"bundleId": app.bundleIdentifier ?: @"",
            @"windowTitle": winTitle,
            @"nodes": nodes,
        };
        return serialize_json_obj(payload);
    }
}

static AXUIElementRef ax_resolve_path(AXUIElementRef root, NSString *pathId) {
    if (!root || !pathId) return NULL;
    NSArray<NSString *> *parts = [pathId componentsSeparatedByString:@"."];
    if (parts.count == 0 || ![parts[0] isEqualToString:@"0"]) return NULL;
    AXUIElementRef current = (AXUIElementRef)CFRetain(root);
    for (NSUInteger idx = 1; idx < parts.count; idx++) {
        NSInteger childIndex = [parts[idx] integerValue];
        if (childIndex < 0) { CFRelease(current); return NULL; }
        CFTypeRef childrenRef = NULL;
        if (AXUIElementCopyAttributeValue(current, kAXChildrenAttribute, &childrenRef) != kAXErrorSuccess || !childrenRef) {
            CFRelease(current);
            return NULL;
        }
        AXUIElementRef next = NULL;
        if (CFGetTypeID(childrenRef) == CFArrayGetTypeID()) {
            CFIndex count = CFArrayGetCount((CFArrayRef)childrenRef);
            if (childIndex < count) {
                next = (AXUIElementRef)CFRetain(CFArrayGetValueAtIndex((CFArrayRef)childrenRef, (CFIndex)childIndex));
            }
        }
        CFRelease(childrenRef);
        CFRelease(current);
        if (!next) return NULL;
        current = next;
    }
    return current;
}

int kw_mac_ax_perform(int pid, const char *path_id, const char *action_utf8, const char *value_utf8) {
    @autoreleasepool {
        if (!AXIsProcessTrusted()) return 1;
        if (!path_id || !action_utf8) return 2;
        AXUIElementRef win = ax_copy_focused_window(pid);
        if (!win) return 3;
        AXUIElementRef target = ax_resolve_path(win, [NSString stringWithUTF8String:path_id]);
        CFRelease(win);
        if (!target) return 4;

        NSString *role = ax_copy_string(target, kAXRoleAttribute) ?: @"";
        NSString *subrole = ax_copy_string(target, kAXSubroleAttribute) ?: @"";
        if (ax_is_secure_element(role, subrole)) {
            CFRelease(target);
            return 5; // Never automate password/secure fields.
        }

        NSString *action = [NSString stringWithUTF8String:action_utf8];
        AXError err = kAXErrorActionUnsupported;
        if ([action isEqualToString:@"set_value"]) {
            if (!value_utf8) { CFRelease(target); return 2; }
            NSString *val = [NSString stringWithUTF8String:value_utf8];
            AXUIElementSetAttributeValue(target, kAXFocusedAttribute, kCFBooleanTrue);
            err = AXUIElementSetAttributeValue(target, kAXValueAttribute, (__bridge CFTypeRef)val);
        } else if ([action isEqualToString:@"focus"]) {
            err = AXUIElementSetAttributeValue(target, kAXFocusedAttribute, kCFBooleanTrue);
        } else {
            CFStringRef axAction = [action isEqualToString:@"press"] ? kAXPressAction : (__bridge CFStringRef)action;
            err = AXUIElementPerformAction(target, axAction);
        }
        CFRelease(target);
        return err == kAXErrorSuccess ? 0 : 6;
    }
}

int kw_mac_input_click(double x, double y, int button, int clicks) {
    @autoreleasepool {
        if (!AXIsProcessTrusted()) return 1;
        if (x <= 2.0 && y <= 2.0) return 2; // Top-left emergency stop corner.
        CGPoint pt = CGPointMake(x, y);
        CGEventType downType = (button == 1) ? kCGEventRightMouseDown : kCGEventLeftMouseDown;
        CGEventType upType = (button == 1) ? kCGEventRightMouseUp : kCGEventLeftMouseUp;
        CGMouseButton cgBtn = (button == 1) ? kCGMouseButtonRight : kCGMouseButtonLeft;
        int count = clicks >= 2 ? 2 : 1;

        CGEventRef move = CGEventCreateMouseEvent(NULL, kCGEventMouseMoved, pt, kCGMouseButtonLeft);
        if (move) { CGEventPost(kCGHIDEventTap, move); CFRelease(move); }
        usleep(20000);

        for (int c = 1; c <= count; c++) {
            CGEventRef down = CGEventCreateMouseEvent(NULL, downType, pt, cgBtn);
            CGEventRef up = CGEventCreateMouseEvent(NULL, upType, pt, cgBtn);
            if (!down || !up) {
                if (down) CFRelease(down);
                if (up) CFRelease(up);
                return 3;
            }
            CGEventSetIntegerValueField(down, kCGMouseEventClickState, c);
            CGEventSetIntegerValueField(up, kCGMouseEventClickState, c);
            CGEventPost(kCGHIDEventTap, down);
            usleep(25000);
            CGEventPost(kCGHIDEventTap, up);
            CFRelease(down);
            CFRelease(up);
            if (c < count) usleep(40000);
        }
        return 0;
    }
}

int kw_mac_input_scroll(double x, double y, int32_t dx, int32_t dy) {
    @autoreleasepool {
        if (!AXIsProcessTrusted()) return 1;
        CGPoint pt = CGPointMake(x, y);
        CGEventRef move = CGEventCreateMouseEvent(NULL, kCGEventMouseMoved, pt, kCGMouseButtonLeft);
        if (move) { CGEventPost(kCGHIDEventTap, move); CFRelease(move); }
        usleep(15000);
        CGEventRef scroll = CGEventCreateScrollWheelEvent(NULL, kCGScrollEventUnitPixel, 2, dy, dx);
        if (!scroll) return 3;
        CGEventPost(kCGHIDEventTap, scroll);
        CFRelease(scroll);
        return 0;
    }
}

int kw_mac_input_drag(double x1, double y1, double x2, double y2) {
    @autoreleasepool {
        if (!AXIsProcessTrusted()) return 1;
        if ((x1 <= 2.0 && y1 <= 2.0) || (x2 <= 2.0 && y2 <= 2.0)) return 2;
        CGPoint p1 = CGPointMake(x1, y1);
        CGPoint p2 = CGPointMake(x2, y2);
        CGEventRef down = CGEventCreateMouseEvent(NULL, kCGEventLeftMouseDown, p1, kCGMouseButtonLeft);
        if (!down) return 3;
        CGEventPost(kCGHIDEventTap, down);
        CFRelease(down);
        usleep(30000);

        const int steps = 8;
        for (int i = 1; i <= steps; i++) {
            double t = (double)i / (double)steps;
            CGPoint pt = CGPointMake(x1 + (x2 - x1) * t, y1 + (y2 - y1) * t);
            CGEventRef drag = CGEventCreateMouseEvent(NULL, kCGEventLeftMouseDragged, pt, kCGMouseButtonLeft);
            if (drag) { CGEventPost(kCGHIDEventTap, drag); CFRelease(drag); }
            usleep(18000);
        }
        CGEventRef up = CGEventCreateMouseEvent(NULL, kCGEventLeftMouseUp, p2, kCGMouseButtonLeft);
        if (up) { CGEventPost(kCGHIDEventTap, up); CFRelease(up); }
        return 0;
    }
}

int kw_mac_input_key_chord(uint16_t keycode, uint64_t modifiers) {
    @autoreleasepool {
        if (!AXIsProcessTrusted()) return 1;
        CGEventRef down = CGEventCreateKeyboardEvent(NULL, (CGKeyCode)keycode, true);
        CGEventRef up = CGEventCreateKeyboardEvent(NULL, (CGKeyCode)keycode, false);
        if (!down || !up) {
            if (down) CFRelease(down);
            if (up) CFRelease(up);
            return 3;
        }
        CGEventFlags flags = (CGEventFlags)modifiers;
        CGEventSetFlags(down, flags);
        CGEventSetFlags(up, flags);
        CGEventPost(kCGHIDEventTap, down);
        usleep(20000);
        CGEventPost(kCGHIDEventTap, up);
        CFRelease(down);
        CFRelease(up);
        return 0;
    }
}

int kw_mac_input_paste_text(const char *utf8) {
    @autoreleasepool {
        if (!AXIsProcessTrusted()) return 1;
        if (!utf8) return 2;
        NSString *text = [NSString stringWithUTF8String:utf8];
        if (!text) return 2;

        NSPasteboard *pb = [NSPasteboard generalPasteboard];
        NSString *saved = [pb stringForType:NSPasteboardTypeString];
        NSInteger savedChange = [pb changeCount];

        [pb clearContents];
        [pb setString:text forType:NSPasteboardTypeString];
        NSInteger injectedChange = [pb changeCount];
        usleep(25000);

        // Cmd+V (macOS virtual keycode 9 = 'v')
        int rc = kw_mac_input_key_chord(9, (uint64_t)kCGEventFlagMaskCommand);
        usleep(120000);

        // Restore previous clipboard only if nobody else wrote to clipboard meanwhile.
        if ([pb changeCount] == injectedChange) {
            [pb clearContents];
            if (saved && savedChange >= 0) {
                [pb setString:saved forType:NSPasteboardTypeString];
            }
        }
        return rc;
    }
}

void kw_mac_banner_set(int visible, const char *text_utf8) {
    // Only display an AppKit panel if an interactive NSApplication runloop exists;
    // headless LaunchAgent daemons safely skip panel UI while preserving Esc monitoring.
    if (!NSApp || ![NSApp isRunning]) return;
    NSString *msg = text_utf8 ? [NSString stringWithUTF8String:text_utf8] : @"白饭军团 · 手机远程控制中（按 Esc 立即停止）";
    dispatch_async(dispatch_get_main_queue(), ^{
        @autoreleasepool {
            if (!visible) {
                if (g_control_banner) [g_control_banner orderOut:nil];
                return;
            }
            NSScreen *mainScreen = [NSScreen mainScreen];
            if (!mainScreen) return;
            CGFloat width = 380.0;
            CGFloat height = 34.0;
            NSRect sf = mainScreen.visibleFrame;
            NSRect frame = NSMakeRect(
                sf.origin.x + (sf.size.width - width) / 2.0,
                sf.origin.y + sf.size.height - height - 8.0,
                width,
                height
            );
            if (!g_control_banner) {
                g_control_banner = [[NSPanel alloc] initWithContentRect:frame
                                                              styleMask:NSWindowStyleMaskBorderless | NSWindowStyleMaskNonactivatingPanel
                                                                backing:NSBackingStoreBuffered
                                                                  defer:NO];
                g_control_banner.level = NSStatusWindowLevel;
                g_control_banner.opaque = NO;
                g_control_banner.backgroundColor = [NSColor colorWithCalibratedRed:0.85 green:0.28 blue:0.12 alpha:0.92];
                g_control_banner.ignoresMouseEvents = YES;
                g_control_banner.hasShadow = YES;
                g_control_banner.sharingType = NSWindowSharingNone;
                g_control_banner.collectionBehavior = NSWindowCollectionBehaviorCanJoinAllSpaces | NSWindowCollectionBehaviorFullScreenAuxiliary;

                g_banner_label = [[NSTextField alloc] initWithFrame:NSMakeRect(12, 7, width - 24, 20)];
                g_banner_label.editable = NO;
                g_banner_label.bezeled = NO;
                g_banner_label.drawsBackground = NO;
                g_banner_label.alignment = NSTextAlignmentCenter;
                g_banner_label.textColor = [NSColor whiteColor];
                g_banner_label.font = [NSFont boldSystemFontOfSize:13.0];
                [g_control_banner.contentView addSubview:g_banner_label];
            } else {
                [g_control_banner setFrame:frame display:YES];
            }
            g_banner_label.stringValue = msg ?: @"";
            [g_control_banner orderFrontRegardless];
        }
    });
}
