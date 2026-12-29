// Invoked on a Rust blocking worker. All screenshot pixels stay in memory.
#import <AppKit/AppKit.h>
#import <ScreenCaptureKit/ScreenCaptureKit.h>
#import <ImageIO/ImageIO.h>
#import <dlfcn.h>

// AppKit reports frames in points. Use the same display identity as capture,
// and preserve the original frame even when its display uses a different scale.
int keepwork_place_screenshot_editor(void *native, uint32_t display, bool canMove, double *original) {
    NSWindow *window = (__bridge NSWindow *)native;
    CGDirectDisplayID target = display ?: CGMainDisplayID();
    if ([window.screen.deviceDescription[@"NSScreenNumber"] unsignedIntValue] == target) return 1;
    if (!canMove) return 0;
    for (NSScreen *screen in NSScreen.screens) {
        if ([screen.deviceDescription[@"NSScreenNumber"] unsignedIntValue] != target) continue;
        NSRect frame = window.frame, area = screen.visibleFrame;
        original[0] = frame.origin.x;
        original[1] = frame.origin.y;
        original[2] = frame.size.width;
        original[3] = frame.size.height;
        CGFloat width = MIN(frame.size.width, area.size.width), height = MIN(frame.size.height, area.size.height);
        [window setFrame:NSMakeRect(NSMidX(area) - width / 2, NSMidY(area) - height / 2, width, height) display:YES];
        if ([window.screen.deviceDescription[@"NSScreenNumber"] unsignedIntValue] == target) return 2;
        [window setFrame:frame display:YES];
        break;
    }
    return 0;
}

// Called on the window thread. Enumerating screens does not capture pixels or
// request Screen Recording permission.
size_t keepwork_list_screenshot_displays(void *native, uint8_t *out, size_t capacity) {
    NSWindow *window = (__bridge NSWindow *)native;
    CGDirectDisplayID main = CGMainDisplayID();
    CGDirectDisplayID current = [window.screen.deviceDescription[@"NSScreenNumber"] unsignedIntValue];
    NSMutableArray *displays = [NSMutableArray array];
    for (NSScreen *screen in NSScreen.screens) {
        NSNumber *number = screen.deviceDescription[@"NSScreenNumber"];
        CGDirectDisplayID display = number.unsignedIntValue;
        if (!display || !CGDisplayIsActive(display) || CGDisplayMirrorsDisplay(display) != kCGNullDirectDisplay) continue;
        CGRect bounds = CGDisplayBounds(display);
        [displays addObject:@{
            @"id": number.stringValue,
            @"name": screen.localizedName ?: @"",
            @"width": @((uint32_t)CGRectGetWidth(bounds)),
            @"height": @((uint32_t)CGRectGetHeight(bounds)),
            @"primary": display == main ? @YES : @NO,
            @"current": display == current ? @YES : @NO
        }];
    }
    NSData *json = [NSJSONSerialization dataWithJSONObject:displays options:0 error:NULL];
    if (!json || json.length > capacity) return 0;
    memcpy(out, json.bytes, json.length);
    return json.length;
}

void keepwork_restore_screenshot_editor_frame(void *native, const double *frame) {
    NSWindow *window = (__bridge NSWindow *)native;
    [window setFrame:NSMakeRect(frame[0], frame[1], frame[2], frame[3]) display:YES];
}

static NSData *encodeJPEG(CGImageRef image, size_t w, size_t h, size_t cap) {
    CGColorSpaceRef color = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
    CGContextRef ctx = CGBitmapContextCreate(NULL, w, h, 8, 0, color, (CGBitmapInfo)kCGImageAlphaNoneSkipLast);
    CGColorSpaceRelease(color);
    if (!ctx) return nil;
    CGContextSetInterpolationQuality(ctx, kCGInterpolationHigh);
    CGContextDrawImage(ctx, CGRectMake(0, 0, w, h), image);
    CGImageRef scaled = CGBitmapContextCreateImage(ctx);
    CGContextRelease(ctx);
    if (!scaled) return nil;
    NSData *result = nil;
    for (NSNumber *quality in @[@0.78, @0.57, @0.38]) {
        NSMutableData *bytes = [NSMutableData data];
        CGImageDestinationRef dest = CGImageDestinationCreateWithData((__bridge CFMutableDataRef)bytes, CFSTR("public.jpeg"), 1, NULL);
        if (!dest) break;
        CGImageDestinationAddImage(dest, scaled, (__bridge CFDictionaryRef)@{(__bridge NSString *)kCGImageDestinationLossyCompressionQuality: quality});
        BOOL ok = CGImageDestinationFinalize(dest);
        CFRelease(dest);
        if (ok && bytes.length > 0 && bytes.length <= cap) { result = bytes; break; }
    }
    CGImageRelease(scaled);
    return result;
}

int keepwork_copy_primary_jpeg(CGImageRef image, size_t w, size_t h, uint8_t *out, size_t capacity, size_t *length) {
    NSData *jpeg = encodeJPEG(image, w, h, capacity);
    if (!jpeg) return 2;
    memcpy(out, jpeg.bytes, jpeg.length);
    *length = jpeg.length;
    return 0;
}

int keepwork_capture_display(uint32_t display, uint8_t *out, size_t capacity, size_t *length, uint32_t *width, uint32_t *height) {
    @autoreleasepool {
        CGDirectDisplayID target = display ?: CGMainDisplayID();
        if (!CGDisplayIsActive(target)) return 5;
        if (!CGPreflightScreenCaptureAccess() && !CGRequestScreenCaptureAccess()) return 1;
        CGRect bounds = CGDisplayBounds(target);
        size_t w = CGRectGetWidth(bounds), h = CGRectGetHeight(bounds);
        if (!w || !h || w > 32767 || h > 32767 || w*h > 32*1024*1024) return 2;
        __block id captured = nil;
        if (@available(macOS 14.0, *)) {
            dispatch_semaphore_t done = dispatch_semaphore_create(0);
            [SCShareableContent getShareableContentExcludingDesktopWindows:NO onScreenWindowsOnly:YES completionHandler:^(SCShareableContent *content, NSError *error) {
                SCDisplay *selected = nil;
                for (SCDisplay *candidate in content.displays) {
                    if (candidate.displayID == target) { selected = candidate; break; }
                }
                if (error || !selected) { dispatch_semaphore_signal(done); return; }
                SCContentFilter *filter = [[SCContentFilter alloc] initWithDisplay:selected excludingWindows:@[]];
                SCStreamConfiguration *config = [[SCStreamConfiguration alloc] init];
                config.width = w;
                config.height = h;
                config.showsCursor = NO;
                [SCScreenshotManager captureImageWithFilter:filter configuration:config completionHandler:^(CGImageRef image, NSError *error) {
                    if (!error && image) captured = CFBridgingRelease(CGImageRetain(image));
                    dispatch_semaphore_signal(done);
                }];
            }];
            if (dispatch_semaphore_wait(done, dispatch_time(DISPATCH_TIME_NOW, 12*NSEC_PER_SEC))) return 3;
        } else {
            // macOS 11–13 predates SCScreenshotManager.
            CGImageRef (*copyDisplay)(CGDirectDisplayID) = dlsym(RTLD_DEFAULT, "CGDisplayCreateImage");
            if (copyDisplay) captured = CFBridgingRelease(copyDisplay(target));
        }
        if (!CGDisplayIsActive(target)) return 5;
        if (!captured) return 4;
        *width = (uint32_t)w;
        *height = (uint32_t)h;
        return keepwork_copy_primary_jpeg((__bridge CGImageRef)captured, w, h, out, capacity, length);
    }
}
