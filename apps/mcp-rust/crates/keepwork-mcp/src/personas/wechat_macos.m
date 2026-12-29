// Window-scoped WeChat adapter. Coordinates are in the captured window's
// logical points. Never capture the entire display or select by process name.
#import <AppKit/AppKit.h>
#import <ApplicationServices/ApplicationServices.h>
#import <ScreenCaptureKit/ScreenCaptureKit.h>
#import <Vision/Vision.h>
#import <Security/Security.h>
#import <CommonCrypto/CommonDigest.h>
#import <unistd.h>

typedef bool (*KWLive)(const void *);
typedef struct { unsigned char r,g,b,a; } Pixel;
bool kw_wechat_available(void) {
    if (@available(macOS 14.0,*)) return true;
    return false;
}
static NSDictionary *fail(NSString *reason) {return @{@"error":reason};}
static NSDictionary *blocked(void){return @{@"state":@"blocked",@"error":@"无法核对 Mac 微信会话或输入框，已停止操作。"};}
static BOOL directSubmission(NSDictionary *packet) {
    return [packet[@"action"] isEqual:@"submit-target-text"] && !packet[@"expectedStamp"];
}
// Only use this before a send can have been dispatched.
static NSDictionary *preflightFailure(NSDictionary *packet, NSString *reason) {
    return directSubmission(packet) ? @{@"state":@"blocked", @"error":reason} : fail(reason);
}
static NSString *digest(NSData *data){
    unsigned char bytes[CC_SHA256_DIGEST_LENGTH];
    CC_SHA256(data.bytes,(CC_LONG)data.length,bytes);
    return [[NSData dataWithBytes:bytes length:sizeof(bytes)] base64EncodedStringWithOptions:0];
}
static bool official(NSRunningApplication *app){
    if(![app.bundleIdentifier isEqualToString:@"com.tencent.xinWeChat"] || app.terminated || !app.launchDate)return false;
    SecCodeRef code=NULL;
    SecRequirementRef req=NULL;
    NSDictionary *attrs=@{(__bridge NSString *)kSecGuestAttributePid:@(app.processIdentifier)};
    bool ok=SecCodeCopyGuestWithAttributes(NULL,(__bridge CFDictionaryRef)attrs,kSecCSDefaultFlags,&code)==errSecSuccess &&
      SecRequirementCreateWithString(CFSTR("anchor apple generic and identifier \"com.tencent.xinWeChat\""),kSecCSDefaultFlags,&req)==errSecSuccess &&
      SecCodeCheckValidity(code,kSecCSDefaultFlags,req)==errSecSuccess;
    if(code)CFRelease(code);
    if(req)CFRelease(req);
    return ok;
}
static NSString *started(NSRunningApplication *app){
    return [NSString stringWithFormat:@"%lld",(long long)(app.launchDate.timeIntervalSince1970*1000)];
}
static NSArray *windows(void){
    return CFBridgingRelease(CGWindowListCopyWindowInfo(kCGWindowListOptionOnScreenOnly|kCGWindowListExcludeDesktopElements,kCGNullWindowID));
}
static CGRect bounds(NSDictionary *entry){
    CGRect r=CGRectZero;
    CGRectMakeWithDictionaryRepresentation((__bridge CFDictionaryRef)entry[(__bridge NSString *)kCGWindowBounds],&r);
    return r;
}
static NSArray *discover(void){
    NSMutableArray *list=[NSMutableArray array];
    for(NSDictionary *entry in windows()){
        CGRect r=bounds(entry);
        if(r.size.width<600 || r.size.height<380 || [entry[(__bridge NSString *)kCGWindowLayer] intValue]!=0)continue;
        NSNumber *pid=entry[(__bridge NSString *)kCGWindowOwnerPID];
        NSRunningApplication *app=[NSRunningApplication runningApplicationWithProcessIdentifier:pid.intValue];
        if(!official(app))continue;
        [list addObject:@{@"pid":pid,@"hwnd":[entry[(__bridge NSString *)kCGWindowNumber] stringValue],@"started":started(app)}];
    }
    return list;
}

static id axAttribute(id element, CFStringRef attribute) {
    if (!element) return nil;
    CFTypeRef value = NULL;
    if (AXUIElementCopyAttributeValue((__bridge AXUIElementRef)element, attribute, &value) != kAXErrorSuccess) return nil;
    return CFBridgingRelease(value);
}

static BOOL axElement(id value) {
    return value && CFGetTypeID((__bridge CFTypeRef)value) == AXUIElementGetTypeID();
}

static CGRect axFrame(id element) {
    id position = axAttribute(element, kAXPositionAttribute);
    id size = axAttribute(element, kAXSizeAttribute);
    CGRect frame = CGRectZero;
    if (!position || !size ||
        CFGetTypeID((__bridge CFTypeRef)position) != AXValueGetTypeID() ||
        CFGetTypeID((__bridge CFTypeRef)size) != AXValueGetTypeID() ||
        !AXValueGetValue((__bridge AXValueRef)position, kAXValueCGPointType, &frame.origin) ||
        !AXValueGetValue((__bridge AXValueRef)size, kAXValueCGSizeType, &frame.size)) return CGRectNull;
    return frame;
}

static BOOL axCanPress(id button) {
    CFArrayRef actions = NULL;
    if (AXUIElementCopyActionNames((__bridge AXUIElementRef)button, &actions) != kAXErrorSuccess) return NO;
    NSArray *names = CFBridgingRelease(actions);
    return [names containsObject:(__bridge NSString *)kAXPressAction];
}

// NSTextView can expose a writable AXValue without an AXEnabled attribute.
// An explicit disabled state or a failed query must still stop the operation.
static BOOL axEditorEnabled(AXUIElementRef editor) {
    CFTypeRef flag = NULL;
    AXError status = AXUIElementCopyAttributeValue(editor, kAXEnabledAttribute, &flag);
    if (status == kAXErrorAttributeUnsupported || status == kAXErrorNoValue) return YES;
    id enabled = CFBridgingRelease(flag);
    return status == kAXErrorSuccess && [enabled isEqual:@YES];
}

// OCR crops and the point-sized pixel buffer share the same window origin.
// At 1x, the default leaves three quarters of a 2x output surface blank.
static SCStreamConfiguration *windowCaptureConfig(CGSize size) API_AVAILABLE(macos(14.0)) {
    SCStreamConfiguration *cfg = [SCStreamConfiguration new];
    cfg.showsCursor = NO;
    cfg.ignoreShadowsSingleWindow = YES;
    cfg.width = (NSUInteger)size.width * 2;
    cfg.height = (NSUInteger)size.height * 2;
    cfg.scalesToFit = YES;
    return cfg;
}

@interface KWChatWindow : NSObject
@property(nonatomic,strong) NSRunningApplication *app;
@property(nonatomic) CGWindowID wid;
@property(nonatomic) CGRect frame;
@property(nonatomic,strong) NSMutableData *rgba;
@property(nonatomic,strong) id bitmap;
@property(nonatomic) int w,h,edge,editor;
@property(nonatomic,strong) NSData *interaction;
@property(nonatomic,strong) id eventSource;
@property(nonatomic) KWLive live;
@property(nonatomic) const void *flag;
@end

@implementation KWChatWindow
- (BOOL)capture API_AVAILABLE(macos(14.0)) {
    if(!_live(_flag) || _app.terminated)return NO;
    dispatch_semaphore_t sem=dispatch_semaphore_create(0);
    __block id img=nil;
    __block CGRect rect=CGRectZero;
    CGWindowID wanted=_wid;
    pid_t pid=_app.processIdentifier;
    [SCShareableContent getShareableContentExcludingDesktopWindows:YES onScreenWindowsOnly:YES completionHandler:^(SCShareableContent *content,NSError *error){
        if (error) { dispatch_semaphore_signal(sem); return; }
        for(SCWindow *win in content.windows){
            if(win.windowID!=wanted || win.owningApplication.processID!=pid || win.windowLayer!=0)continue;
            rect=win.frame;
            if(rect.size.width<600 || rect.size.height<380 || rect.size.width*rect.size.height>10000000)break;
            SCContentFilter *filter=[[SCContentFilter alloc] initWithDesktopIndependentWindow:win];
            SCStreamConfiguration *cfg=windowCaptureConfig(rect.size);
            [SCScreenshotManager captureImageWithFilter:filter configuration:cfg completionHandler:^(CGImageRef image,NSError *err){
                if(image && !err)img=CFBridgingRelease(CGImageRetain(image));
                dispatch_semaphore_signal(sem);
            }];
            return;
        }
        dispatch_semaphore_signal(sem);
    }];
    if(dispatch_semaphore_wait(sem,dispatch_time(DISPATCH_TIME_NOW,5*NSEC_PER_SEC)) || !img || !_live(_flag))return NO;
    if(_w && !CGRectEqualToRect(rect,_frame))return NO;
    _frame=rect;_w=(int)rect.size.width;_h=(int)rect.size.height;_bitmap=img;
    _rgba=[NSMutableData dataWithLength:(NSUInteger)_w*_h*4];
    CGColorSpaceRef space=CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
    CGContextRef ctx=CGBitmapContextCreate(_rgba.mutableBytes,_w,_h,8,_w*4,space,kCGImageAlphaPremultipliedLast|kCGBitmapByteOrder32Big);
    CGColorSpaceRelease(space);
    if(!ctx)return NO;
    CGContextDrawImage(ctx,CGRectMake(0,0,_w,_h),(__bridge CGImageRef)img);
    CGContextRelease(ctx);
    return YES;
}
- (Pixel)pixel:(int)x y:(int)y {
    if(x<0 || y<0 || x>=_w || y>=_h)return (Pixel){0};
    return ((const Pixel *)_rgba.bytes)[y*_w+x];
}
- (NSString *)hash:(CGRect)r {
    if(!CGRectContainsRect(CGRectMake(0,0,_w,_h),r) || CGRectIsEmpty(r))return nil;
    NSMutableData *data=[NSMutableData data];
    for(int y=(int)r.origin.y;y<(int)CGRectGetMaxY(r);y++)
        [data appendBytes:(const Pixel*)_rgba.bytes+y*_w+(int)r.origin.x length:(NSUInteger)r.size.width*4];
    return digest(data);
}
- (NSArray *)ocr:(CGRect)region {
    if(CGRectIsEmpty(region) || !CGRectContainsRect(CGRectMake(0,0,_w,_h),region))return @[];
    CGImageRef crop=CGImageCreateWithImageInRect((__bridge CGImageRef)_bitmap,CGRectApplyAffineTransform(region,CGAffineTransformMakeScale(2,2)));
    if(!crop)return @[];
    VNRecognizeTextRequest *req=[VNRecognizeTextRequest new];
    req.recognitionLanguages=@[@"zh-Hans",@"en-US"];req.recognitionLevel=VNRequestTextRecognitionLevelAccurate;
    req.usesLanguageCorrection=NO;
    VNImageRequestHandler *handler=[[VNImageRequestHandler alloc] initWithCGImage:crop options:@{}];
    CGImageRelease(crop);
    if(![handler performRequests:@[req] error:nil])return @[];
    NSMutableArray *lines=[NSMutableArray array];
    for(VNRecognizedTextObservation *obs in req.results){
        VNRecognizedText *t=[obs topCandidates:1].firstObject;
        if(!t.string.length || t.confidence<0.48)continue;
        CGRect b=obs.boundingBox;
        [lines addObject:@{@"text":t.string,@"x":@(region.origin.x+b.origin.x*region.size.width),
          @"y":@(region.origin.y+(1-CGRectGetMidY(b))*region.size.height),@"height":@(b.size.height*region.size.height)}];
    }
    [lines sortUsingComparator:^NSComparisonResult(NSDictionary *a,NSDictionary *b){return [a[@"y"] compare:b[@"y"]];}];
    return lines;
}
- (BOOL)layout {
    // Look for the divider between the session sidebar and the transcript,
    // then the long horizontal input border. Reject a collapsed sidebar.
    int edge=0,best=0;
    for(int x=206;x<MIN(470,_w-330);x++){
        int hits=0;
        for(int y=68;y<_h-18;y+=4){
            int left=[self pixel:x-3 y:y].g,right=[self pixel:x+3 y:y].g;
            int mid=[self pixel:x y:y].g;
            if(abs(left-right)>=6 || (mid+5<left && mid+5<right))hits++;
        }
        if(hits>best){best=hits;edge=x;}
    }
    if(best<(_h-86)/7 || edge<206)return NO;
    _edge=edge;_editor=0;
    for(int y=_h-94;y>MAX(_h-410,142);y--){
        int marks=0;
        for(int x=edge+25;x<_w-25;x+=10){
            int mid=[self pixel:x y:y].g,below=[self pixel:x y:y+5].g;
            if(below>215 && mid<below-6)marks++;
        }
        if(marks>(_w-edge-50)/13){_editor=y;break;}
    }
    return YES;
}
- (NSArray *)rows {
    NSMutableArray *rows=[NSMutableArray array];
    // Keep the avatar out of Vision's text region. At 1x even a narrow strip
    // can merge with the title and leave only the message preview.
    NSArray *lines=[self ocr:CGRectMake(110,51,_edge-114,MIN(_h-52,405))];
    for(NSUInteger i=0;i<lines.count && rows.count<5;i++){
        NSDictionary *line=lines[i];
        int x=[line[@"x"] intValue],y=[line[@"y"] intValue];
        if(x<103 || x>151 || y<62 || [line[@"height"] doubleValue]<10)continue;
        NSString *name=line[@"text"];
        NSString *preview=@"";
        for(NSInteger j=i+1;j<(NSInteger)lines.count;j++){
            NSDictionary *next=lines[j];
            int delta=[next[@"y"] intValue]-y;
            if(delta>29)break;
            if(delta>12 && abs([next[@"x"] intValue]-x)<10){
                preview=next[@"text"];i=j;break;
            }
        }
        // A lone left-aligned line may be a preview whose title was missed.
        // Accept a single-line row only alongside a right-aligned time label.
        if (!preview.length) {
            BOOL aligned = NO;
            for (NSDictionary *other in lines) {
                int right = [other[@"x"] intValue];
                if (right > MAX(x + 50, _edge - 90) && abs([other[@"y"] intValue] - y) <= 5 &&
                    [other[@"height"] doubleValue] <= 15 && [other[@"text"] length] <= 12) {
                    aligned = YES;
                    break;
                }
            }
            if (!aligned) continue;
        }
        name=[name stringByReplacingOccurrencesOfString:@"\\s+(?:\\d{1,2}[:：]\\d{2}|昨天|星期[一二三四五六日天])$" withString:@"" options:NSRegularExpressionSearch range:NSMakeRange(0,name.length)];
        int avatar=x-30,cy=y+9;
        // Sample the avatar interior, never the surrounding selection color.
        int contrast=0;
        for(int a=-9;a<=9;a+=3)for(int b=-9;b<=9;b+=3)
            if(abs([self pixel:avatar+a y:cy+b].g-[self pixel:x-6 y:cy].g)>12)contrast++;
        if(contrast<8 || !name.length || name.length>200 || preview.length>500)continue;
        NSString *key=[self hash:CGRectMake(avatar-9,cy-9,18,18)];
        if(key)[rows addObject:@{@"name":name,@"preview":preview,@"time":@"",@"pinned":@NO,@"draftAnchor":key,@"cy":@(cy)}];
    }
    return rows;
}
- (NSDictionary *)unique:(NSDictionary *)p {
    NSDictionary *hit=nil;
    for(NSDictionary *row in [self rows]){
        BOOL same=[row[@"name"] isEqual:p[@"recipient"]],avatar=[row[@"draftAnchor"] isEqual:p[@"draftAnchor"]];
        if(same || avatar){
            if(!same || !avatar || hit)return nil;
            hit=row;
        }
    }
    return hit;
}
- (NSString *)heading:(NSString *)target {
    NSArray *lines=[self ocr:CGRectMake(_edge+5,2,MIN(620,_w-_edge-108),58)];
    for(NSDictionary *line in lines) {
        NSString *s=line[@"text"];
        if([line[@"x"] intValue]>_edge+55 || [s containsString:@"…"] || [s containsString:@"..."])continue;
        NSString *bare=[s stringByReplacingOccurrencesOfString:@"\\s*[(（][0-9]{1,5}[）)]$" withString:@"" options:NSRegularExpressionSearch range:NSMakeRange(0,s.length)];
        if([s isEqual:target] || [bare isEqual:target])return s;
    }
    return nil;
}
- (NSData *)inputState {
    // Track physical input while our own events go directly to the verified process.
    const CGEventType types[] = {kCGEventKeyDown, kCGEventKeyUp, kCGEventFlagsChanged,
        kCGEventLeftMouseDown, kCGEventRightMouseDown, kCGEventOtherMouseDown,
        kCGEventMouseMoved, kCGEventLeftMouseDragged, kCGEventRightMouseDragged,
        kCGEventOtherMouseDragged, kCGEventScrollWheel};
    uint32_t counts[sizeof(types) / sizeof(types[0])];
    for (size_t i = 0; i < sizeof(types) / sizeof(types[0]); i++)
        counts[i] = CGEventSourceCounterForEventType(kCGEventSourceStateHIDSystemState, types[i]);
    return [NSData dataWithBytes:counts length:sizeof(counts)];
}
- (BOOL)unchangedInput {
    return !_interaction || [_interaction isEqual:[self inputState]];
}
- (BOOL)front {
    if(!_live(_flag) || !_app.active || _app.terminated || !AXIsProcessTrusted() || ![self unchangedInput])return NO;
    for(NSDictionary *e in windows()){
        if([e[(__bridge NSString *)kCGWindowOwnerPID] intValue]==_app.processIdentifier && [e[(__bridge NSString *)kCGWindowLayer] intValue]==0)
            return [e[(__bridge NSString *)kCGWindowNumber] unsignedIntValue]==_wid && CGRectEqualToRect(bounds(e),_frame);
    }
    return NO;
}
- (BOOL)ownsScreenPoint:(CGPoint)point {
    if (![self front] || !CGRectContainsPoint(_frame, point)) return NO;
    for(NSDictionary *e in windows()){
        if(!CGRectContainsPoint(bounds(e),point))continue;
        return [e[(__bridge NSString *)kCGWindowNumber] unsignedIntValue] == _wid;
    }
    return NO;
}
- (BOOL)click:(CGPoint)point {
    if(point.x<=0 || point.x>=_w || point.y<=0 || point.y>=_h)return NO;
    point.x+=_frame.origin.x;point.y+=_frame.origin.y;
    if (![self ownsScreenPoint:point]) return NO;
    CGEventSourceRef source=(__bridge CGEventSourceRef)_eventSource;
    CGEventRef down=CGEventCreateMouseEvent(source,kCGEventLeftMouseDown,point,kCGMouseButtonLeft);
    CGEventRef up=CGEventCreateMouseEvent(source,kCGEventLeftMouseUp,point,kCGMouseButtonLeft);
    BOOL ok=down && up && [self ownsScreenPoint:point];
    if(ok){
        CGEventSetIntegerValueField(down,kCGMouseEventClickState,1);
        CGEventSetIntegerValueField(up,kCGMouseEventClickState,1);
        CGEventPostToPid(_app.processIdentifier,down);
        CGEventPostToPid(_app.processIdentifier,up);
    }
    if(down)CFRelease(down);
    if(up)CFRelease(up);
    return ok;
}
- (NSString *)stamp {
    return _editor>140?[self hash:CGRectMake(_edge+6,64,_w-_edge-22,_editor-64)]:nil;
}
- (CGPoint)sendPoint:(BOOL)active {
    if(!_editor)return CGPointZero;
    for(int y=_h-24;y>=_h-53;y-=3){
        for(int x=_w-110;x<_w-28;x++){
            Pixel p=[self pixel:x y:y];
            if(active ? !(p.g>129 && p.r+61<p.g && p.b+25<p.g) :
                !(p.g>205 && p.g<245 && abs(p.r-p.g)<5))continue;
            int count=0,label=0;
            for(int dx=0;dx<40;dx++)for(int dy=-8;dy<=8;dy++){
                Pixel c=[self pixel:x+dx y:y+dy];
                if(abs(p.r-c.r)+abs(p.g-c.g)+abs(p.b-c.b)<15)count++;
                if(active ? c.r>222 : c.g<p.g-30)label++;
            }
            if(count>445 && label>16 && label<230)return CGPointMake(x+20,y);
        }
    }
    return CGPointZero;
}
- (BOOL)emptyEditor {
    if(!_editor || [self sendPoint:NO].x<1 || [self sendPoint:YES].x>0)return NO;
    for(int y=_editor+6;y<_h-59;y+=2)for(int x=_edge+16;x<_w-24;x+=2){
        Pixel c=[self pixel:x y:y];
        if(c.g<195 && (x>_edge+29 || y>_editor+35))return NO;
    }
    return YES;
}
- (NSDictionary *)bubbles:(BOOL)group {
    NSString *stamp=[self stamp];
    if(!stamp)return fail(@"请展开微信聊天输入区后重试");
    NSMutableArray *messages=[NSMutableArray array];
    CGRect r=CGRectMake(_edge+5,64,_w-_edge-16,_editor-68);
    NSArray *lines=[self ocr:r];
    int lastBottom=0;
    for(NSDictionary *line in lines){
        int x=[line[@"x"] intValue],y=[line[@"y"] intValue];
        if(y<83 || y>_editor-13 || x<=_edge+48 || x>=_w-56)continue;
        Pixel bg=[self pixel:x-5 y:y];
        BOOL out=bg.g>=217 && bg.r+32<bg.g && bg.b+32<bg.g;
        BOOL in=bg.g>=253 && bg.r>=253 && bg.b>=253;
        if(!in && !out)continue;
        int top=y,bottom=y;
        while(top>64 && abs([self pixel:x-5 y:top].r-bg.r)<6)top--;
        while(bottom<_editor && abs([self pixel:x-5 y:bottom].r-bg.r)<6)bottom++;
        if(top<=64 || bottom>=_editor || bottom-top<25 || bottom-top>260)continue;
        int left=x-5,right=x;
        while(left>_edge && abs([self pixel:left y:top+5].r-bg.r)<6)left--;
        while(right<_w && abs([self pixel:right y:top+5].r-bg.r)<6)right++;
        if((in && (left<_edge+42 || left>_edge+96)) || (out && (right<_w-96 || right>_w-42)))continue;
        if(right-left<24 || x>=right)continue;
        NSString *key=[self hash:CGRectMake(left+2,top+2,right-left-4,bottom-top-4)];
        if(!key)continue;
        NSString *text=line[@"text"];
        if(y<lastBottom && messages.count){
            NSMutableDictionary *previous=messages.lastObject;
            previous[@"text"]=[previous[@"text"] stringByAppendingFormat:@"\n%@",text];
        }else{
            [messages addObject:[@{@"direction":out?@"out":@"in",@"text":text,@"id":key} mutableCopy]];
        }
        lastBottom=bottom;
    }
    while(messages.count>20)[messages removeObjectAtIndex:0];
    return @{@"stamp":stamp,@"messages":messages,@"group":@(group),@"empty":@([self emptyEditor]),
             @"atTail":@(lastBottom && _editor-lastBottom>2 && _editor-lastBottom<30)};
}
- (BOOL)key:(CGKeyCode)key {
    if(![self front])return NO;
    CGEventSourceRef source=(__bridge CGEventSourceRef)_eventSource;
    CGEventRef down=CGEventCreateKeyboardEvent(source,key,true),up=CGEventCreateKeyboardEvent(source,key,false);
    bool ok=down && up && [self front];
    if(ok){
        CGEventSetFlags(down,kCGEventFlagMaskCommand);
        CGEventSetFlags(up,kCGEventFlagMaskCommand);
        CGEventPostToPid(_app.processIdentifier,down);
        CGEventPostToPid(_app.processIdentifier,up);
    }
    if(down)CFRelease(down);
    if(up)CFRelease(up);
    return ok;
}
- (BOOL)quiet:(double)seconds {
    return CGEventSourceSecondsSinceLastEventType(kCGEventSourceStateHIDSystemState,kCGAnyInputEventType)>seconds &&
        !(CGEventSourceFlagsState(kCGEventSourceStateHIDSystemState)&
          (kCGEventFlagMaskCommand|kCGEventFlagMaskControl|kCGEventFlagMaskAlternate|kCGEventFlagMaskShift));
}

// Limit AX hit testing to the editor and button in the verified chat. A label
// inside the button or a text node inside the editor can be the deepest hit.
- (id)controlAt:(CGPoint)point button:(BOOL)button unsupported:(BOOL *)unsupported {
    if (unsupported) *unsupported = NO;
    point.x += _frame.origin.x;
    point.y += _frame.origin.y;
    if (![self ownsScreenPoint:point]) return nil;
    pid_t pid = _app.processIdentifier;
    id application = CFBridgingRelease(AXUIElementCreateApplication(pid));
    if (!application) return nil;
    AXUIElementSetMessagingTimeout((__bridge AXUIElementRef)application, 0.3);
    id window = axAttribute(application, kAXFocusedWindowAttribute);
    if (!axElement(window)) {
        if (unsupported) *unsupported = YES;
        return nil;
    }
    AXUIElementSetMessagingTimeout((__bridge AXUIElementRef)window, 0.3);
    if (!CGRectEqualToRect(axFrame(window), _frame)) return nil;
    AXUIElementRef hit = NULL;
    AXError status = AXUIElementCopyElementAtPosition((__bridge AXUIElementRef)application, point.x, point.y, &hit);
    if (status != kAXErrorSuccess) {
        if (unsupported) *unsupported = status == kAXErrorNoValue || status == kAXErrorNotImplemented;
        return nil;
    }
    id element = CFBridgingRelease(hit);
    for (int depth = 0; depth < 4 && axElement(element); depth++) {
        AXUIElementRef ref = (__bridge AXUIElementRef)element;
        AXUIElementSetMessagingTimeout(ref, 0.3);
        pid_t owner = 0;
        if (AXUIElementGetPid(ref, &owner) != kAXErrorSuccess || owner != pid) return nil;
        NSString *role = axAttribute(element, kAXRoleAttribute);
        BOOL isButton = [role isEqual:@"AXButton"];
        BOOL isEditor = [role isEqual:@"AXTextArea"] || [role isEqual:@"AXTextField"];
        if (isButton || isEditor) {
            CGRect rect = axFrame(element);
            CGRect chat = CGRectMake(_frame.origin.x + _edge, _frame.origin.y + _editor, _w - _edge, _h - _editor);
            if (isButton != button || ![axAttribute(element, kAXWindowAttribute) isEqual:window] ||
                !CGRectContainsRect(chat, rect) || !CGRectContainsPoint(rect, point)) return nil;
            if (button) {
                NSString *label = axAttribute(element, kAXTitleAttribute);
                if (![label isKindOfClass:NSString.class] || !label.length) label = axAttribute(element, kAXDescriptionAttribute);
                if (![label isEqual:@"发送"] && ![label isEqual:@"Send"]) return nil;
            } else {
                NSString *subrole = axAttribute(element, kAXSubroleAttribute);
                if ([subrole isEqual:@"AXSecureTextField"] || [subrole isEqual:@"AXSearchField"]) return nil;
            }
            return element;
        }
        if ([role isEqual:@"AXWindow"] || [role isEqual:@"AXApplication"]) break;
        element = axAttribute(element, kAXParentAttribute);
    }
    if (unsupported) *unsupported = YES;
    return nil;
}

- (BOOL)recheckChat:(NSDictionary *)packet title:(NSString *)title stamp:(NSString *)stamp API_AVAILABLE(macos(14.0)) {
    return [self front] && [self capture] && [self layout] && [stamp isEqual:[self stamp]] &&
        [self unique:packet] && [[self heading:packet[@"recipient"]] isEqual:title] &&
        [self quiet:0.15] && [self front];
}

- (NSDictionary *)confirmSubmission:(NSDictionary *)packet title:(NSString *)title
                              field:(id)field input:(CGPoint)input API_AVAILABLE(macos(14.0)) {
    // Give WeChat time to redraw after the single send action.
    for (int attempt = 0; attempt < 4; attempt++) {
        usleep(250000);
        if (![self front] || ![self quiet:0.15] || ![self capture] || ![self layout] ||
            ![[self heading:packet[@"recipient"]] isEqual:title] || ![self front]) break;
        if (![self emptyEditor]) continue;
        if (_interaction && ![self unique:packet]) break;
        if (field) {
            if (![[self controlAt:input button:NO unsupported:NULL] isEqual:field]) break;
            if (![axAttribute(field, kAXValueAttribute) isEqual:@""]) continue;
        }
        if ([self quiet:0.15] && [self front]) return @{@"state":@"submitted"};
        break;
    }
    return @{@"state":@"unknown"};
}

// A nil result allows the clipboard path only before attempting an AX edit.
- (NSDictionary *)applyControls:(NSDictionary *)packet title:(NSString *)title stamp:(NSString *)stamp
                          empty:(BOOL)empty API_AVAILABLE(macos(14.0)) {
    BOOL sending = [packet[@"action"] isEqual:@"submit-target-text"];
    NSString *body = packet[@"text"];
    CGPoint input = CGPointMake((_edge + _w) / 2, (_editor + _h) / 2);
    BOOL unsupported = NO;
    id field = [self controlAt:input button:NO unsupported:&unsupported];
    if (!field) return unsupported ? nil : blocked();
    id draft = axAttribute(field, kAXValueAttribute);
    if (![draft isKindOfClass:NSString.class]) return nil;
    AXUIElementRef editor = (__bridge AXUIElementRef)field;
    if (!axEditorEnabled(editor)) return blocked();
    if (empty && [draft length]) return blocked();
    if (!empty && (!sending || ![draft isEqual:body])) return blocked();
    Boolean writable = false;
    if (AXUIElementIsAttributeSettable(editor, kAXValueAttribute, &writable) != kAXErrorSuccess || !writable) return nil;
    id button = nil;
    if (sending) {
        button = [self controlAt:[self sendPoint:!empty] button:YES unsupported:&unsupported];
        if (!button) return unsupported ? nil : blocked();
        if (!axCanPress(button)) return nil;
    }
    if (empty) {
        if (![self recheckChat:packet title:title stamp:stamp] || ![self emptyEditor] ||
            ![[self controlAt:input button:NO unsupported:NULL] isEqual:field] ||
            !axEditorEnabled(editor) || ![axAttribute(field, kAXValueAttribute) isEqual:@""] ||
            ![self quiet:0.15] || ![self front]) return blocked();
        if (AXUIElementSetAttributeValue(editor, kAXValueAttribute, (__bridge CFStringRef)body) != kAXErrorSuccess) return blocked();
        usleep(180000);
    }
    if (![self recheckChat:packet title:title stamp:stamp] ||
        ![[self controlAt:input button:NO unsupported:NULL] isEqual:field] ||
        ![axAttribute(field, kAXValueAttribute) isEqual:body]) return blocked();
    if (!sending) return @{@"state":@"filled"};
    CGPoint send = [self sendPoint:YES];
    if (!send.x || ![[self controlAt:send button:YES unsupported:NULL] isEqual:button] ||
        ![axAttribute(button, kAXEnabledAttribute) isEqual:@YES] ||
        ![axAttribute(field, kAXValueAttribute) isEqual:body] || ![self quiet:0.15] || ![self front]) return blocked();
    // The provider may time out after dispatch. Never retry with a mouse click.
    AXError result = AXUIElementPerformAction((__bridge AXUIElementRef)button, kAXPressAction);
    if (result == kAXErrorSuccess) {
        return [self confirmSubmission:packet title:title field:field input:input];
    }
    return @{@"state":@"unknown"};
}

- (NSDictionary *)act:(NSDictionary *)p API_AVAILABLE(macos(14.0)) {
    NSString *op=p[@"action"],*name=p[@"recipient"],*body=p[@"text"];
    if(![self capture])return preflightFailure(p,@"无法截取微信窗口，请将微信主窗口移到当前桌面并取消最小化，再点刷新。");
    if(![self layout])return preflightFailure(p,@"未识别到微信会话列表，请展开左侧会话列表并放大窗口，再点刷新。");
    if([op isEqual:@"read"]){
        NSArray *rows=[self rows];
        return @{@"status":@"仅可预览会话",@"rows":rows,@"notice":rows.count?@"可按会话读取当前可见的文字，识别结果可能有误。":@"未识别到微信会话，请展开会话列表。"};
    }
    BOOL reading=[op isEqual:@"read-visual-chat"],sending=[op isEqual:@"submit-target-text"];
    if(!reading && !sending && ![op isEqual:@"fill-target-draft"])return blocked();
    if(!name.length || !p[@"draftAnchor"] || (!reading && !body.length))return blocked();
    NSDictionary *row=[self unique:p];
    if(!row)return preflightFailure(p,@"请刷新微信会话列表，检查联系人名称和头像");
    NSString *expected=p[@"expectedStamp"];
    BOOL automatic=expected || [p[@"observeOnly"] boolValue];
    BOOL direct=directSubmission(p);
    if(!automatic && !_app.active){
        [_app activateWithOptions:0];
        for (int i = 0; i < 20 && _live(_flag) && ![self front]; i++) usleep(50000);
    }
    if((!reading || automatic) && ![self front])return blocked();
    if(direct){
        _eventSource=CFBridgingRelease(CGEventSourceCreate(kCGEventSourceStatePrivate));
        if(!_eventSource)return blocked();
        _interaction=[self inputState];
    }
    NSString *title=[self heading:name];
    // Bind the direct send to the verified row even when the current title matches.
    if(direct || (!title && !automatic)){
        if(![self front] || ![self capture] || ![self layout] || !(row=[self unique:p]) ||
           ![self click:CGPointMake(_edge-45,[row[@"cy"] intValue])])return preflightFailure(p,@"无法安全切换会话，请检查辅助功能权限");
        usleep(450000);
        if(![self capture] || ![self layout] || ![self unique:p])return preflightFailure(p,@"微信会话已变化");
        title=[self heading:name];
    }
    if(!title)return preflightFailure(p,@"不能确认微信聊天标题");
    if(!_editor)return preflightFailure(p,@"未识别到微信输入框，请使用浅色模式并展开聊天输入区。");
    if(reading){
        NSDictionary *result=[self bubbles:![title isEqual:name]];
        if(![self capture] || ![self layout] || ![[self stamp] isEqual:result[@"stamp"]] ||
           ![[self heading:name] isEqual:title] || ![self unique:p])return fail(@"会话内容发生变化，请重新读取");
        return result;
    }
    NSString *stamp=[self stamp];
    if(!stamp || (expected && (![expected isEqual:stamp] || ![self quiet:3] || ![self emptyEditor])))return blocked();
    BOOL empty=[self emptyEditor];
    if(!empty && (!sending || [self sendPoint:YES].x==0))return blocked();
    if(!direct){
        NSDictionary *result = [self applyControls:p title:title stamp:stamp empty:empty];
        if(result)return result;
    }
    if (![self recheckChat:p title:title stamp:stamp] || empty != [self emptyEditor]) return blocked();
    CGPoint input=CGPointMake((_edge+_w)/2,_editor+26);
    int edge=_edge,editor=_editor;
    NSPasteboard *pb=NSPasteboard.generalPasteboard;
    if(empty){
        if(![self click:input])return blocked();
        usleep(100000);
        if(![self recheckChat:p title:title stamp:stamp] || _edge!=edge || _editor!=editor ||
            ![self emptyEditor])return blocked();
        [pb clearContents];
        if(![pb setString:body forType:NSPasteboardTypeString])return blocked();
        NSInteger pasted=pb.changeCount;
        if(![[pb stringForType:NSPasteboardTypeString] isEqual:body] ||
            pb.changeCount!=pasted || ![self key:9])return blocked(); // Cmd+V
        usleep(220000);
        if(!sending)return @{@"state":@"paste-requested"};
    }
    if(![self recheckChat:p title:title stamp:stamp] || _edge!=edge || _editor!=editor)return blocked();
    CGPoint send=[self sendPoint:YES];
    if(!send.x || ![self click:input])return blocked();
    usleep(65000);
    NSInteger seq=pb.changeCount;
    if(![self key:0] || ![self key:8])return blocked(); // Cmd+A, Cmd+C
    for(int i=0;i<25 && pb.changeCount==seq;i++)usleep(20000);
    NSInteger copied=pb.changeCount;
    NSString *text=[pb stringForType:NSPasteboardTypeString];
    if(copied==seq || ![[text stringByReplacingOccurrencesOfString:@"\r\n" withString:@"\n"]
                       isEqual:[body stringByReplacingOccurrencesOfString:@"\r\n" withString:@"\n"]] ||
       [pb availableTypeFromArray:@[NSPasteboardTypeFileURL,NSPasteboardTypePNG,NSPasteboardTypeTIFF]]){
        [self click:input];
        return direct ? preflightFailure(p,@"无法核对微信输入框中的正文，已停止操作。") : blocked();
    }
    if(![self recheckChat:p title:title stamp:stamp] || _edge!=edge || _editor!=editor ||
        !CGPointEqualToPoint(send,[self sendPoint:YES]) || pb.changeCount!=copied || ![self click:send])return blocked();
    return [self confirmSubmission:p title:title field:nil input:CGPointZero];
}
@end

static NSDictionary *perform(NSDictionary *packet,KWLive live,const void *flag){
    if(@available(macOS 14.0,*)){
        if(!CGPreflightScreenCaptureAccess()){
            if([packet[@"action"] isEqual:@"discover"])CGRequestScreenCaptureAccess();
            return preflightFailure(packet,@"请在系统设置的隐私与安全性中允许屏幕录制，然后重新打开桌面端。");
        }
        if([packet[@"action"] isEqual:@"discover"]){
            NSDictionary *ask=@{(__bridge NSString *)kAXTrustedCheckOptionPrompt:@YES};
            if(!AXIsProcessTrustedWithOptions((__bridge CFDictionaryRef)ask))return fail(@"请在系统设置的隐私与安全性中允许辅助功能，然后重新打开桌面端。");
            return @{@"windows":discover()};
        }
        if(directSubmission(packet) && !AXIsProcessTrusted())
            return preflightFailure(packet,@"请在系统设置的隐私与安全性中允许辅助功能，然后重新打开桌面端。");
        NSDictionary *grant=packet[@"window"];
        pid_t pid=[grant[@"pid"] intValue];
        NSRunningApplication *app=[NSRunningApplication runningApplicationWithProcessIdentifier:pid];
        if(!official(app) || ![started(app) isEqual:grant[@"started"]])return preflightFailure(packet,@"Mac 微信已重新启动，请重新连接");
        KWChatWindow *window=[KWChatWindow new];
        window.app=app;window.wid=(CGWindowID)[grant[@"hwnd"] longLongValue];window.flag=flag;window.live=live;
        return [window act:packet];
    }
    return preflightFailure(packet,@"微信窗口识别需要 macOS 14 或更新版本");
}
size_t kw_wechat_request(const uint8_t *bytes,size_t length,uint8_t *out,size_t cap,KWLive live,const void *flag){
    @autoreleasepool {
        @try {
            NSDictionary *p=[NSJSONSerialization JSONObjectWithData:[NSData dataWithBytes:bytes length:length] options:0 error:nil];
            if(![p isKindOfClass:NSDictionary.class] || !live(flag))return 0;
            NSData *result=[NSJSONSerialization dataWithJSONObject:perform(p,live,flag) options:0 error:nil];
            if(!result.length || result.length>cap)return 0;
            memcpy(out,result.bytes,result.length);
            return result.length;
        } @catch(NSException *exception){return 0;}
    }
}
