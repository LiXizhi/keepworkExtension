#import <AppKit/AppKit.h>
#import <Foundation/Foundation.h>
#include <stddef.h>
#include <stdint.h>

// Updates NSApp.applicationIconImage on the main thread from raw PNG bytes so
// the macOS Dock icon reflects the active 大肥鱼 expression without reinstalling.
int keepwork_set_macos_app_icon(const uint8_t *bytes, size_t len) {
    if (bytes == NULL || len == 0) {
        return 0;
    }
    NSData *data = [NSData dataWithBytes:bytes length:len];
    if (data == nil) {
        return 0;
    }
    dispatch_block_t apply = ^{
        NSImage *image = [[NSImage alloc] initWithData:data];
        if (image != nil && NSApp != nil) {
            [NSApp setApplicationIconImage:image];
        }
    };
    if ([NSThread isMainThread]) {
        apply();
    } else {
        dispatch_async(dispatch_get_main_queue(), apply);
    }
    return 1;
}
