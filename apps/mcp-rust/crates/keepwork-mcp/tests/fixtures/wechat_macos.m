// Exercise the native sender with synthetic controls, clipboard and input.
#import <AppKit/AppKit.h>
#import <ApplicationServices/ApplicationServices.h>
#include <assert.h>

static NSString *draft, *buttonTitle;
static int writes, presses, clicks;
static BOOL opaque, wrongWindow, disabled, disabledEditor, editTimeout, changedChat, pressTimeout, keepDraft;
static BOOL changedText, revoked, noHitTesting;
static BOOL captureUnavailable, missingRow, changedChatAfterPress, visualClearBeforeAX;
static int clearAfterCaptures, confirmationCaptures;
static BOOL axOnly, staleCopy, attachment, clipboardChanged, userInput, editorMoved, sendObscured;
static int pastes, copies, sent, selected, inputSerial;
static NSString *clipboard;
static NSInteger clipboardCount;

@interface FixturePasteboard : NSObject
@end
@implementation FixturePasteboard
+ (instancetype)generalPasteboard { return [self new]; }
- (NSInteger)changeCount { return clipboardCount; }
- (NSInteger)clearContents { clipboard = nil; return ++clipboardCount; }
- (BOOL)setString:(NSString *)text forType:(NSString *)type {
    assert([type isEqual:NSPasteboardTypeString]);
    clipboard = text;
    clipboardCount++;
    return YES;
}
- (NSString *)stringForType:(NSString *)type { return clipboard; }
- (NSString *)availableTypeFromArray:(NSArray *)types { return attachment ? NSPasteboardTypePNG : nil; }
@end

static int axBodyReads;
static BOOL axOpaque, axSwitched;
static AXError fixtureChat(NSString *node, CFStringRef name, CFTypeRef *out) {
    NSDictionary *roles=@{@"testWindow":@"AXWindow",@"testTitle":@"AXStaticText",
        @"testMessages":@"AXScrollArea",@"testMessage":@"AXStaticText",@"testDraft":@"AXTextArea",
        @"testOffscreen":@"AXStaticText",@"testSidebar":@"AXStaticText"};
    id value=nil;
    if (CFEqual(name,kAXRoleAttribute)) value=roles[node];
    if (CFEqual(name,kAXChildrenAttribute) && !axOpaque) {
        if ([node isEqual:@"testWindow"]) value=@[@"testTitle",@"testMessages",@"testSidebar"];
        if ([node isEqual:@"testMessages"]) value=@[@"testOffscreen",@"testMessage",@"testDraft"];
    }
    if (CFEqual(name,kAXValueAttribute)) {
        if ([node isEqual:@"testTitle"]) value=axSwitched && axBodyReads ? @"新会话" : @"合成会话";
        else { assert([node isEqual:@"testMessage"]); axBodyReads++; value=@"可见消息"; }
    }
    CGRect frame=CGRectMake(315,120,100,30);
    if ([node isEqual:@"testWindow"]) frame=CGRectMake(0,0,880,640);
    if ([node isEqual:@"testTitle"]) frame=CGRectMake(320,12,110,23);
    if ([node isEqual:@"testMessages"]) frame=CGRectMake(300,60,580,420);
    if ([node isEqual:@"testOffscreen"]) frame=CGRectMake(310,490,100,30);
    if ([node isEqual:@"testSidebar"]) frame=CGRectMake(100,90,80,22);
    if (CFEqual(name,kAXPositionAttribute)) { *out=AXValueCreate(kAXValueCGPointType,&frame.origin); return kAXErrorSuccess; }
    if (CFEqual(name,kAXSizeAttribute)) { *out=AXValueCreate(kAXValueCGSizeType,&frame.size); return kAXErrorSuccess; }
    *out=CFBridgingRetain(value);
    return value ? kAXErrorSuccess : kAXErrorAttributeUnsupported;
}

static AXError fixtureAttribute(AXUIElementRef ref, CFStringRef name, CFTypeRef *out) {
    NSString *element = (__bridge NSString *)ref;
    if ([element hasPrefix:@"test"]) return fixtureChat(element,name,out);
    BOOL field = [element isEqual:@"editor"];
    id result = nil;
    if (CFEqual(name, kAXFocusedWindowAttribute)) result = @"window";
    if (CFEqual(name, kAXWindowAttribute)) result = wrongWindow ? @"other" : @"window";
    if (CFEqual(name, kAXRoleAttribute)) result = opaque ? @"AXWindow" : field ? @"AXTextArea" : @"AXButton";
    if (CFEqual(name, kAXValueAttribute) && field) result = draft;
    if (CFEqual(name, kAXTitleAttribute)) result = buttonTitle;
    if (CFEqual(name, kAXEnabledAttribute) && field && disabledEditor) result = @NO;
    if (CFEqual(name, kAXEnabledAttribute) && !field) result = @(!disabled && draft.length);
    CGRect rect = [element isEqual:@"window"] ? CGRectMake(100, 100, 800, 600) :
        field ? CGRectMake(410, 530, 480, 110) : CGRectMake(810, 650, 80, 40);
    if (CFEqual(name, kAXPositionAttribute)) {
        *out = AXValueCreate(kAXValueCGPointType, &rect.origin);
        return kAXErrorSuccess;
    }
    if (CFEqual(name, kAXSizeAttribute)) {
        *out = AXValueCreate(kAXValueCGSizeType, &rect.size);
        return kAXErrorSuccess;
    }
    *out = CFBridgingRetain(result);
    return result ? kAXErrorSuccess : kAXErrorAttributeUnsupported;
}

static AXError writeValue(AXUIElementRef ref, CFStringRef name, CFTypeRef value) {
    assert(CFEqual(ref, CFSTR("editor")) && CFEqual(name, kAXValueAttribute) && !draft.length);
    writes++;
    draft = changedText ? @"another draft" : (__bridge NSString *)value;
    return editTimeout ? kAXErrorCannotComplete : kAXErrorSuccess;
}

static AXError press(AXUIElementRef ref, CFStringRef action) {
    assert(CFEqual(ref, CFSTR("send")) && CFEqual(action, kAXPressAction));
    presses++;
    if (!keepDraft && !clearAfterCaptures) draft = @"";
    return pressTimeout ? kAXErrorCannotComplete : kAXErrorSuccess;
}

static AXError hitTest(AXUIElementRef app, float x, float y, AXUIElementRef *hit) {
    assert(CFEqual(app, CFSTR("app")) && x > 400);
    if (noHitTesting) return kAXErrorNotImplemented;
    *hit = (AXUIElementRef)CFBridgingRetain(y < 650 ? @"editor" : @"send");
    return kAXErrorSuccess;
}

#define AXUIElementCreateApplication(pid) ((AXUIElementRef)CFBridgingRetain(@"app"))
#define AXUIElementCopyAttributeValue fixtureAttribute
#define AXUIElementGetTypeID CFStringGetTypeID
#define AXUIElementCopyElementAtPosition hitTest
#define AXUIElementSetMessagingTimeout(element, timeout) ((void)(element))
#define AXUIElementGetPid(element, pid) (*(pid) = 42, kAXErrorSuccess)
#define AXUIElementIsAttributeSettable(element, name, flag) (*(flag) = true, kAXErrorSuccess)
#define AXUIElementCopyActionNames(button, names) (*(names) = (CFArrayRef)CFBridgingRetain(@[@"AXPress"]), kAXErrorSuccess)
#define AXUIElementSetAttributeValue writeValue
#define AXUIElementPerformAction press
#define CGEventSourceCreate(state) ((CGEventSourceRef)CFBridgingRetain(@"private source"))
#define CGEventPostToPid(pid, event) abort()
#define NSPasteboard FixturePasteboard
#define usleep(delay) ((void)0)
#import "../../src/personas/wechat_macos.m"

@interface ListWindow : KWChatWindow
@end
@implementation ListWindow
- (BOOL)capture { return YES; }
- (NSArray *)ocr:(CGRect)region {
    assert(region.origin.x == 110 && CGRectGetMaxX(region) == self.edge - 4);
    return @[
        @{@"x":@353, @"y":@87, @"height":@12, @"text":@"12:34"},
        @{@"x":@116, @"y":@108, @"height":@17, @"text":@"只有预览，不能当作联系人"},
        @{@"x":@116, @"y":@153, @"height":@16, @"text":@"合成会话"},
        @{@"x":@117, @"y":@173, @"height":@15, @"text":@"消息预览"},
        @{@"x":@355, @"y":@217, @"height":@12, @"text":@"11:12"},
        @{@"x":@116, @"y":@218, @"height":@16, @"text":@"文件传输助手"}
    ];
}
@end

static void checkList(void) API_AVAILABLE(macos(14.0)) {
    SCStreamConfiguration *cfg = windowCaptureConfig(CGSizeMake(1104, 846));
    assert(cfg.scalesToFit && cfg.width == 2208 && cfg.height == 1692);
    assert(!cfg.showsCursor && cfg.ignoreShadowsSingleWindow);
    ListWindow *window = [ListWindow new];
    window.w = 1104;
    window.h = 846;
    window.rgba = [NSMutableData dataWithLength:window.w * window.h * sizeof(Pixel)];
    Pixel *pixels = window.rgba.mutableBytes;
    NSDictionary *read = @{@"action":@"read"};
    assert([window act:read][@"error"] != nil);
    for (int y = 0; y < window.h; y++) {
        for (int x = 0; x < window.w; x++) {
            int g = x < 395 ? 235 : (y == 675 ? 236 : 249);
            if (x > 72 && x < 100) g = 60;
            pixels[y * window.w + x] = (Pixel){g, g, g, 255};
        }
    }
    NSDictionary *snapshot = [window act:read];
    assert([snapshot[@"status"] isEqual:@"仅可预览会话"]);
    assert(window.edge == 392 && window.editor == 675);
    NSArray *rows = snapshot[@"rows"];
    assert(rows.count == 2);
    assert([rows[0][@"name"] isEqual:@"合成会话"] && [rows[0][@"preview"] isEqual:@"消息预览"]);
    assert([rows[1][@"name"] isEqual:@"文件传输助手"] && [rows[1][@"draftAnchor"] length] == 44);
}

@interface FakeApp : NSObject
@end
@implementation FakeApp
- (BOOL)isActive { return YES; }
- (pid_t)processIdentifier { return 42; }
@end

@interface FakeWindow : KWChatWindow
@end
@implementation FakeWindow
// Keep preview retries inside the fixture, without raising a real window.
- (BOOL)preparePreviewRetry { return YES; }
- (BOOL)previewVisible { return YES; }
- (BOOL)capture {
    if ((presses || sent) && ++confirmationCaptures == clearAfterCaptures) draft = @"";
    if (copies && !sent && clipboardChanged) clipboardCount++;
    if (copies && !sent && userInput) inputSerial++;
    if (copies && !sent && editorMoved) self.editor = 410;
    if (captureUnavailable) self.captureFailure = @"无法截取微信窗口，请将微信主窗口移到当前桌面并取消最小化，再点刷新。";
    return !captureUnavailable;
}
- (BOOL)layout { return YES; }
- (NSData *)inputState { return [NSData dataWithBytes:&inputSerial length:sizeof(inputSerial)]; }
- (BOOL)front { return (!revoked || !writes) && [self unchangedInput]; }
- (BOOL)ownsScreenPoint:(CGPoint)point { return CGRectContainsPoint(self.frame, point); }
- (BOOL)quiet:(double)seconds { return YES; }
- (NSDictionary *)unique:(NSDictionary *)packet { return missingRow ? nil : @{@"cy":@140}; }
- (NSString *)heading:(NSString *)target {
    return (changedChat && (writes || copies)) || (changedChatAfterPress && (presses || sent)) ? @"another" : target;
}
- (NSString *)stamp { return @"snapshot"; }
- (BOOL)emptyEditor { return draft.length == 0 || (visualClearBeforeAX && presses); }
- (CGPoint)sendPoint:(BOOL)active { return active == (draft.length > 0) ? CGPointMake(750,570) : CGPointZero; }
- (BOOL)click:(CGPoint)point {
    if (![self front]) return NO;
    if (sendObscured && CGPointEqualToPoint(point, CGPointMake(750, 570))) return NO;
    clicks++;
    if (CGPointEqualToPoint(point, CGPointMake(255, 140))) {
        selected++;
    } else if (CGPointEqualToPoint(point, CGPointMake(750, 570))) {
        sent++;
        if (!keepDraft && !clearAfterCaptures) draft = @"";
    } else {
        assert(CGPointEqualToPoint(point, CGPointMake(550, 426)));
    }
    return YES;
}
- (BOOL)key:(CGKeyCode)key {
    assert([self front]);
    if (key == 9) {
        assert(!draft.length);
        pastes++;
        draft = clipboard;
    } else if (key == 8) {
        copies++;
        if (!staleCopy) {
            clipboard = draft;
            clipboardCount++;
        }
    } else {
        assert(key == 0);
    }
    return YES;
}
@end

static NSDictionary *check(NSString *action, NSString *expected, int edits, int axPresses, int mouseClicks) API_AVAILABLE(macos(14.0)) {
    FakeWindow *window = [FakeWindow new];
    window.app = (NSRunningApplication *)[FakeApp new];
    window.frame = CGRectMake(100,100,800,600);
    window.w = 800; window.h = 600; window.editor = 400; window.edge = 300;
    NSDictionary *packet = @{@"action":action, @"recipient":@"fixture", @"draftAnchor":@"avatar", @"text":@"你好\n🌱"};
    writes = presses = clicks = confirmationCaptures = pastes = copies = sent = selected = inputSerial = 0;
    clipboard = nil;
    NSDictionary *reply = axOnly ? [window applyControls:packet title:@"fixture" stamp:@"snapshot" empty:[window emptyEditor]] : [window act:packet];
    assert(expected ? [reply[@"state"] isEqual:expected] : !reply[@"state"]);
    assert(writes == edits && presses == axPresses && clicks == mouseClicks);
    return reply;
}

static void checkDirectSend(void) API_AVAILABLE(macos(14.0)) {
    NSString *send = @"submit-target-text", *body = @"你好\n🌱";
    // This control advertises AXPress, but a direct send must never call it.
    draft = @"";
    check(send, @"submitted", 0, 0, 4);
    assert(selected == 1 && pastes == 1 && copies == 1 && sent == 1);
    draft = body;
    check(send, @"submitted", 0, 0, 3);
    assert(selected == 1 && !pastes && copies == 1 && sent == 1);
    draft = @"你好\r\n🌱";
    check(send, @"submitted", 0, 0, 3);
    assert(!pastes && sent == 1);
    draft = @"my existing draft";
    check(send, @"blocked", 0, 0, 3);
    assert(!pastes && copies == 1 && !sent && [draft isEqual:@"my existing draft"]);
    draft = @"";
    staleCopy = YES;
    check(send, @"blocked", 0, 0, 4);
    assert(pastes == 1 && copies == 1 && !sent && [clipboard isEqual:body]);
    staleCopy = NO;
    attachment = YES;
    check(send, @"blocked", 0, 0, 3);
    assert(!pastes && copies == 1 && !sent);
    attachment = NO;
    clipboardChanged = YES;
    check(send, @"blocked", 0, 0, 2);
    assert(copies == 1 && !sent);
    clipboardChanged = NO;
    userInput = YES;
    check(send, @"blocked", 0, 0, 2);
    assert(copies == 1 && !sent);
    userInput = NO;
    editorMoved = YES;
    check(send, @"blocked", 0, 0, 2);
    assert(copies == 1 && !sent);
    editorMoved = NO;
    sendObscured = YES;
    check(send, @"blocked", 0, 0, 2);
    assert(copies == 1 && !sent);
    sendObscured = NO;
    changedChat = YES;
    check(send, @"blocked", 0, 0, 2);
    assert(copies == 1 && !sent);
    changedChat = NO;
    clearAfterCaptures = 3;
    check(send, @"submitted", 0, 0, 3);
    assert(copies == 1 && sent == 1 && confirmationCaptures == 3);
    draft = body;
    changedChatAfterPress = YES;
    check(send, @"unknown", 0, 0, 3);
    assert(copies == 1 && sent == 1 && confirmationCaptures == 1);
    changedChatAfterPress = NO;
    clearAfterCaptures = 0;
    keepDraft = YES;
    check(send, @"unknown", 0, 0, 3);
    assert(copies == 1 && sent == 1 && confirmationCaptures == 4);
    keepDraft = NO;
    draft = @"";
    opaque = YES;
    check(@"fill-target-draft", @"paste-requested", 0, 0, 1);
    assert(!selected && pastes == 1 && !copies && !sent);
    opaque = NO;
}

@interface PreviewWindow : KWChatWindow
@property int captures, raises;
@property BOOL moved, lostFocus, blank;
@end
@implementation PreviewWindow
- (BOOL)capture {
    self.captures++;
    self.frame = CGRectMake(self.moved && self.captures > 1 ? 10 : 0, 0, 880, 640);
    return self.captures == 2 || self.blank;
}
- (BOOL)preparePreviewRetry { self.raises++; return YES; }
- (BOOL)previewVisible { return !self.lostFocus; }
- (BOOL)front { return NO; }
- (BOOL)layout { return self.captures == 2; }
- (NSArray *)rows { return @[]; }
@end

static void checkPreviewRetry(void) API_AVAILABLE(macos(14.0)) {
    CGRect frame=CGRectMake(368,212,880,640);
    NSDictionary *target=@{(__bridge NSString *)kCGWindowBounds:CFBridgingRelease(CGRectCreateDictionaryRepresentation(frame)),
        (__bridge NSString *)kCGWindowOwnerPID:@42, (__bridge NSString *)kCGWindowNumber:@99,
        (__bridge NSString *)kCGWindowLayer:@0};
    NSMutableDictionary *other=[target mutableCopy];
    other[(__bridge NSString *)kCGWindowNumber]=@100;
    assert(previewOnTop(@[target,other],42,99,frame));
    assert(!previewOnTop(@[other,target],42,99,frame));
    assert(!previewOnTop(@[target],43,99,frame));
    assert(!previewOnTop(@[target],42,99,CGRectOffset(frame,1,0)));
    KWChatWindow *empty=[KWChatWindow new];
    empty.w=880; empty.h=640;
    empty.rgba=[NSMutableData dataWithLength:880*640*4];
    assert([[empty previewFailure] containsString:@"空白"]);
    empty.captureFailure=@"窗口读取失败";
    assert([[empty previewFailure] isEqual:@"窗口读取失败"]);
    for (int mode=0; mode<4; mode++) {
        PreviewWindow *window = [PreviewWindow new];
        window.moved = mode==1;
        window.lostFocus = mode==2;
        window.blank = mode==3;
        NSDictionary *result = [window act:@{@"action":@"read"}];
        assert(window.captures==2 && window.raises==1);
        assert((result[@"rows"] != nil) == (mode==0 || mode==3));
    }
    for (NSString *action in @[@"read-visual-chat", @"fill-target-draft", @"submit-target-text"]) {
        PreviewWindow *window = [PreviewWindow new];
        assert([window act:@{@"action":action}][@"error"]);
        assert(window.captures==1 && window.raises==0);
    }
}

static void checkWindowFrame(void) API_AVAILABLE(macos(14.0)) {
    KWFirstFrame *output = [KWFirstFrame new];
    CVPixelBufferRef pixels = NULL;
    assert(CVPixelBufferCreate(NULL, 64, 32, kCVPixelFormatType_32BGRA, NULL, &pixels) == 0);
    CMVideoFormatDescriptionRef format = NULL;
    assert(CMVideoFormatDescriptionCreateForImageBuffer(NULL, pixels, &format) == 0);
    CMSampleBufferRef sample = NULL;
    CMSampleTimingInfo time = {kCMTimeInvalid, kCMTimeZero, kCMTimeInvalid};
    assert(CMSampleBufferCreateReadyWithImageBuffer(NULL, pixels, format, &time, &sample) == 0);
    NSArray *info = (__bridge NSArray *)CMSampleBufferGetSampleAttachmentsArray(sample, true);
    NSMutableDictionary *entry = info.firstObject;
    for (NSNumber *status in @[@(SCFrameStatusIdle), @(SCFrameStatusBlank), @(SCFrameStatusStopped)]) {
        entry[SCStreamFrameInfoStatus] = status;
        [output acceptFrame:sample];
        assert(!output.finished);
    }
    entry[SCStreamFrameInfoStatus] = @(SCFrameStatusComplete);
    CVPixelBufferLockBaseAddress(pixels,0);
    memset(CVPixelBufferGetBaseAddress(pixels),255,CVPixelBufferGetBytesPerRow(pixels)*32);
    CVPixelBufferUnlockBaseAddress(pixels,0);
    [output acceptFrame:sample];
    assert(!output.finished && output.sawBlank);
    CVPixelBufferLockBaseAddress(pixels,0);
    memset(CVPixelBufferGetBaseAddress(pixels)+16*CVPixelBufferGetBytesPerRow(pixels),0,64*4);
    for (int i=0; i<64; i++)
        ((uint8_t *)CVPixelBufferGetBaseAddress(pixels))[16*CVPixelBufferGetBytesPerRow(pixels)+i*4+3]=255;
    CVPixelBufferUnlockBaseAddress(pixels,0);
    [output acceptFrame:sample];
    assert(output.finished && output.image);
    assert(captureScale((__bridge CGImageRef)output.image,CGSizeMake(32,16))==2);
    assert(captureScale((__bridge CGImageRef)output.image,CGSizeMake(64,32))==1);
    assert(captureScale((__bridge CGImageRef)output.image,CGSizeMake(64,16))==0);
    [output finish:nil];
    assert(CGImageGetWidth((__bridge CGImageRef)output.image) == 64);
    KWFirstFrame *cancelled = [KWFirstFrame new];
    [cancelled finish:nil];
    [cancelled acceptFrame:sample];
    assert(!cancelled.image);
    CFRelease(sample);
    CFRelease(format);
    CVPixelBufferRelease(pixels);
}

static bool chatLive(const void *flag) { return !revoked; }
static void checkAccessibleChat(void) {
    KWAXRead scan={42,CGRectMake(0,0,880,640),chatLive,NULL,NSProcessInfo.processInfo.systemUptime+6,900};
    NSDictionary *view=axChat(@"testWindow",&scan,@{@"action":@"read"});
    assert([view[@"rows"][0][@"name"] isEqual:@"合成会话"] && axBodyReads==0);
    NSMutableDictionary *read=[@{@"action":@"read-visual-chat",@"recipient":@"其他",
        @"draftAnchor":view[@"rows"][0][@"draftAnchor"]} mutableCopy];
    assert(axChat(@"testWindow",&scan,read)[@"error"] && axBodyReads==0);
    read[@"recipient"]=@"合成会话";
    NSDictionary *result=axChat(@"testWindow",&scan,read);
    assert([result[@"messages"][0][@"text"] isEqual:@"可见消息"] && axBodyReads==1);
    axSwitched=YES; axBodyReads=0;
    assert(axChat(@"testWindow",&scan,read)[@"error"] && axBodyReads==1);
    axSwitched=NO; axOpaque=YES;
    assert(axChat(@"testWindow",&scan,read)[@"error"]);
    axOpaque=NO; revoked=YES;
    assert(axChat(@"testWindow",&scan,read)[@"error"]);
    revoked=NO;
}

int main(void) {
    @autoreleasepool {
        if (@available(macOS 14.0, *)) {
            checkAccessibleChat();
            checkPreviewRetry();
            checkWindowFrame();
            checkList();
            NSString *send = @"submit-target-text";
            buttonTitle = @"发送";
            draft = @"";
            captureUnavailable = YES;
            NSDictionary *failure = check(send, @"blocked", 0, 0, 0);
            assert([failure[@"error"] containsString:@"无法截取微信窗口"]);
            assert([check(@"read", nil, 0, 0, 0)[@"error"] isEqual:failure[@"error"]]);
            captureUnavailable = NO;
            missingRow = YES;
            failure = check(send, @"blocked", 0, 0, 0);
            assert([failure[@"error"] containsString:@"请刷新微信会话列表"]);
            assert([check(@"fill-target-draft", nil, 0, 0, 0)[@"error"] isEqual:failure[@"error"]]);
            missingRow = NO;
            checkDirectSend();
            draft = @"";
            check(@"fill-target-draft", @"filled", 1, 0, 0);
            axOnly = YES;
            check(send, @"submitted", 0, 1, 0);
            check(send, @"submitted", 1, 1, 0);
            clearAfterCaptures = 3;
            check(send, @"submitted", 1, 1, 0);
            assert(confirmationCaptures == 3);
            visualClearBeforeAX = YES;
            check(send, @"submitted", 1, 1, 0);
            assert(confirmationCaptures == 3);
            visualClearBeforeAX = NO;
            changedChatAfterPress = YES;
            check(send, @"unknown", 1, 1, 0);
            assert(confirmationCaptures == 1);
            changedChatAfterPress = NO;
            clearAfterCaptures = 0;
            draft = @"existing";
            check(send, @"blocked", 0, 0, 0);
            assert([draft isEqual:@"existing"]);
            draft = @"";
            disabledEditor = YES;
            check(send, @"blocked", 0, 0, 0);
            disabledEditor = NO;
            wrongWindow = YES;
            check(send, @"blocked", 0, 0, 0);
            wrongWindow = NO;
            buttonTitle = @"取消";
            check(send, @"blocked", 0, 0, 0);
            buttonTitle = @"Send";
            opaque = YES;
            check(send, nil, 0, 0, 0);
            opaque = NO;
            noHitTesting = YES;
            check(send, nil, 0, 0, 0);
            noHitTesting = NO;
            editTimeout = YES;
            check(send, @"blocked", 1, 0, 0);
            editTimeout = NO;
            disabled = YES;
            check(send, @"blocked", 0, 0, 0);
            disabled = NO;
            draft = @"";
            changedText = YES;
            check(send, @"blocked", 1, 0, 0);
            changedText = NO;
            draft = @"";
            revoked = YES;
            check(send, @"blocked", 1, 0, 0);
            revoked = NO;
            draft = @"";
            changedChat = YES;
            check(send, @"blocked", 1, 0, 0);
            changedChat = NO;
            pressTimeout = YES;
            check(send, @"unknown", 0, 1, 0);
            pressTimeout = NO;
            keepDraft = YES;
            check(send, @"unknown", 1, 1, 0);
            assert(confirmationCaptures == 4);
        }
    }
    return 0;
}
