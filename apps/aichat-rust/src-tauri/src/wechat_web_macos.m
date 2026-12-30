#import <WebKit/WebKit.h>
#import <QuartzCore/QuartzCore.h>
#import <objc/runtime.h>

typedef void (*KWReply)(void *, const char *);
static char chatKey;

static WKWebsiteDataStore *chatStore(NSUUID *profile) {
    if (@available(macOS 14.0, *)) {
        if (profile) return [WKWebsiteDataStore dataStoreForIdentifier:profile];
    }
    return WKWebsiteDataStore.nonPersistentDataStore;
}

static BOOL chatURL(NSURL *url) {
    return [url.scheme.lowercaseString isEqual:@"https"] && !url.user && !url.password &&
        (!url.port || url.port.integerValue == 443) && url.host &&
        [@[@"web.wechat.com", @"web2.wechat.com", @"wx.qq.com", @"wx2.qq.com"] containsObject:url.host.lowercaseString];
}

// A native child view sits above HTML regardless of CSS z-index. Exclude
// the host popover from both painting and mouse targeting without resizing WebKit.
@interface KWChatSurface : NSView
@property(nonatomic) NSRect menuRect;
@end
@implementation KWChatSurface
- (NSView *)hitTest:(NSPoint)point {
    if(NSPointInRect([self convertPoint:point fromView:self.superview],self.menuRect))return nil;
    return [super hitTest:point];
}
- (void)clipMenu:(NSRect)rect {
    self.menuRect=NSIntersectionRect(rect,self.bounds);
    if(NSIsEmptyRect(self.menuRect)){self.layer.mask=nil;return;}
    CAShapeLayer *mask=[CAShapeLayer layer];
    mask.frame=self.bounds;
    mask.fillRule=kCAFillRuleEvenOdd;
    CGMutablePathRef path=CGPathCreateMutable();
    CGPathAddRect(path,NULL,self.bounds);
    CGPathAddRect(path,NULL,self.menuRect);
    mask.path=path;
    CGPathRelease(path);
    self.layer.mask=mask;
}
@end

@class KWChatWindow;
@interface KWChatPageObserver : NSObject <WKScriptMessageHandler>
@property(nonatomic,weak) KWChatWindow *chat;
@end

@interface KWChatWindow : NSObject <WKNavigationDelegate, NSWindowDelegate>
@property(nonatomic,strong) NSWindow *window;
@property(nonatomic,strong) NSView *root;
@property(nonatomic,weak) WKWebView *owner;
@property(nonatomic,strong) WKWebView *web;
@property(nonatomic,strong) NSButton *read;
@property(nonatomic,strong) NSTextField *hint;
@property(nonatomic,copy) NSString *session;
@property(nonatomic,copy) NSString *script;
@property(nonatomic,copy) NSString *draft;
@property(nonatomic,strong) NSUUID *profile;
@property(nonatomic) NSUInteger generation;
@property(nonatomic) NSUInteger actionSerial;
@property(nonatomic) BOOL inlineTools;
@property(nonatomic) BOOL background;
@property(nonatomic) BOOL online, retried, refreshing;
@property(nonatomic,copy) NSString *loadFailure;
@property(nonatomic,strong) NSStackView *loadingView;
@property(nonatomic,strong) NSTextField *loadingLabel;
@property(nonatomic,copy) NSString *pageScript;
@property(nonatomic) NSUInteger pageCheck;
@property(nonatomic) KWReply reply;
@property(nonatomic) void *context;
@end

static void cancelChatAction(KWChatWindow *chat);

@implementation KWChatWindow
- (void)finish:(NSString *)text {
    void *context = self.context;
    self.context = NULL;
    self.read.enabled = NO;
    if (context) self.reply(context, text.UTF8String);
}
- (void)windowWillClose:(NSNotification *)note { [self dispose]; }
- (void)dispose {
    cancelChatAction(self);
    self.generation++;
    [self finish:nil];
    self.pageCheck++;
    [self.web stopLoading];
    self.web.navigationDelegate = nil;
    self.window.delegate = nil;
    objc_setAssociatedObject(self.owner, &chatKey, nil, OBJC_ASSOCIATION_RETAIN_NONATOMIC);
}
- (void)webView:(WKWebView *)web decidePolicyForNavigationAction:(WKNavigationAction *)action decisionHandler:(void (^)(WKNavigationActionPolicy))handler {
    BOOL ok = action.targetFrame && chatURL(action.request.URL);
    if (@available(macOS 11.3, *)) ok = ok && !action.shouldPerformDownload;
    handler(ok ? WKNavigationActionPolicyAllow : WKNavigationActionPolicyCancel);
    if (!ok && action.targetFrame.mainFrame) {
        self.hint.stringValue = @"已阻止非微信页面跳转";
        if(!self.loadingView.hidden)self.loadFailure=@"微信网页跳转受限";
    }
}
- (void)webView:(WKWebView *)web decidePolicyForNavigationResponse:(WKNavigationResponse *)response decisionHandler:(void (^)(WKNavigationResponsePolicy))handler {
    handler(chatURL(response.response.URL) && response.canShowMIMEType ? WKNavigationResponsePolicyAllow : WKNavigationResponsePolicyCancel);
}
- (void)setPageOnline:(BOOL)online {
    if(self.online==online)return;
    self.online=online;
    if(self.session && self.inlineTools){
        // The host rechecks through its authenticated session. This event
        // carries neither a session identifier nor the sign-in state.
        [self.owner evaluateJavaScript:@"window.dispatchEvent(new Event('aichat:wechat-state-change'))" completionHandler:nil];
    }
}
- (void)showLoading:(NSString *)message {
    if(message && [message isEqual:@"正在加载微信网页版…"]){
        if(self.retried)message=@"微信网页版正在重试…";
        else if(self.refreshing)message=@"正在重新加载微信网页版…";
    }
    self.loadingLabel.stringValue=message ?: @"";
    self.loadingView.hidden=!message;
}
- (void)prepareLoadingView {
    self.loadingLabel=[NSTextField labelWithString:@"正在加载微信网页版…"];
    self.loadingLabel.textColor=NSColor.secondaryLabelColor;
    self.loadingLabel.font=[NSFont systemFontOfSize:15];
    NSButton *refresh=[NSButton buttonWithTitle:@"刷新" target:self action:@selector(refreshPage)];
    refresh.bezelStyle=NSBezelStyleRounded;
    self.loadingView=[NSStackView stackViewWithViews:@[self.loadingLabel,refresh]];
    self.loadingView.orientation=NSUserInterfaceLayoutOrientationVertical;
    self.loadingView.alignment=NSLayoutAttributeCenterX;
    self.loadingView.spacing=12;
    self.loadingView.translatesAutoresizingMaskIntoConstraints=NO;
    [self.root addSubview:self.loadingView];
    [NSLayoutConstraint activateConstraints:@[
        [self.loadingView.centerXAnchor constraintEqualToAnchor:self.root.centerXAnchor],
        [self.loadingView.centerYAnchor constraintEqualToAnchor:self.root.centerYAnchor]
    ]];
}
// Reuse the same website data store and isolated scripts, but discard the
// stalled view. Detach its delegate before stopping any pending navigation.
- (void)restartWebView {
    self.pageCheck++;
    self.generation++;
    WKWebView *old=self.web;
    old.navigationDelegate=nil;
    [old stopLoading];
    WKWebView *fresh=[[WKWebView alloc] initWithFrame:self.root.bounds configuration:old.configuration];
    fresh.autoresizingMask=NSViewWidthSizable | NSViewHeightSizable;
    fresh.pageZoom=old.pageZoom;
    fresh.navigationDelegate=self;
    self.web=fresh;
    [old removeFromSuperview];
    [self.root addSubview:fresh positioned:NSWindowBelow relativeTo:self.loadingView];
    [self load];
}
- (void)refreshPage {
    self.retried=NO;
    self.refreshing=YES;
    self.loadFailure=nil;
    cancelChatAction(self);
    [self restartWebView];
}
- (void)recoverPage {
    if(!self.inlineTools || !self.web.navigationDelegate)return;
    self.pageCheck++;
    [self setPageOnline:NO];
    cancelChatAction(self);
    if(self.retried || self.refreshing){
        NSString *reason=self.loadFailure ?: (self.web.loading ? @"微信网页版加载超时" : @"微信网页版未显示内容");
        [self showLoading:[reason stringByAppendingString:@"，请刷新重试"]];
        return;
    }
    self.retried=YES;
    self.loadFailure=nil;
    [self restartWebView];
}
- (void)checkPage {
    if(!self.inlineTools || self.loadingView.hidden)return;
    NSUInteger attempt=++self.pageCheck;
    __weak KWChatWindow *weakSelf=self;
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW,(self.web.loading?20:6)*NSEC_PER_SEC),dispatch_get_main_queue(),^{
        KWChatWindow *chat=weakSelf;
        if(chat && attempt==chat.pageCheck && !chat.root.hidden && !chat.loadingView.hidden)[chat recoverPage];
    });
}
- (void)pageState:(NSString *)state {
    if([state isEqual:@"blank"]){
        [self setPageOnline:NO];
        [self showLoading:@"正在加载微信网页版…"];
        [self checkPage];
    }else if([state isEqual:@"online"] || [state isEqual:@"offline"]){
        self.pageCheck++;
        self.refreshing=NO;
        self.loadFailure=nil;
        [self showLoading:nil];
        [self setPageOnline:[state isEqual:@"online"]];
    }
}
- (void)webViewWebContentProcessDidTerminate:(WKWebView *)web {
    if(web!=self.web)return;
    self.loadFailure=@"微信网页进程已退出";
    [self recoverPage];
}
- (void)webView:(WKWebView *)web didStartProvisionalNavigation:(WKNavigation *)nav {
    if(web!=self.web || !self.inlineTools)return;
    [self setPageOnline:NO];
    [self showLoading:@"正在加载微信网页版…"];
    [self checkPage];
}
- (void)webView:(WKWebView *)web didFailNavigation:(WKNavigation *)nav withError:(NSError *)error {
    if(web!=self.web || error.code==NSURLErrorCancelled)return;
    self.loadFailure=[NSString stringWithFormat:@"微信网页加载失败（%ld）%@",(long)error.code,error.localizedDescription];
    [self recoverPage];
}
- (void)webView:(WKWebView *)web didFinishNavigation:(WKNavigation *)nav {
    if(web!=self.web || !self.inlineTools)return;
    [self checkPage];
    // A missed script message must not leave the loading label covering the page.
    NSUInteger attempt=self.pageCheck;
    if(!chatURL(web.URL) || self.loadingView.hidden)return;
    [web evaluateJavaScript:@"globalThis.kwPageState?.()" inFrame:nil inContentWorld:WKContentWorld.defaultClientWorld
        completionHandler:^(id value,NSError *error){
            if(web==self.web && attempt==self.pageCheck && [value isKindOfClass:NSString.class] && ![value isEqual:@"blank"])
                [self pageState:value];
        }];
}
- (void)webView:(WKWebView *)web didFailProvisionalNavigation:(WKNavigation *)navigation withError:(NSError *)error {
    [self webView:web didFailNavigation:navigation withError:error];
    if (error.code != NSURLErrorCancelled) self.hint.stringValue = @"无法载入微信网页版，请重试或用浏览器打开";
}
- (void)load {
    self.hint.stringValue = @"扫码登录后打开会话，可导入当前可见的文字消息（最多 20 条）";
    if(self.inlineTools){
        [self setPageOnline:NO];
        [self showLoading:@"正在加载微信网页版…"];
    }
    [self.web loadRequest:[NSURLRequest requestWithURL:[NSURL URLWithString:@"https://web.wechat.com/"]
        cachePolicy:NSURLRequestReloadIgnoringLocalCacheData timeoutInterval:20]];
    [self checkPage];
}
- (void)readChat {
    if (!self.context || !self.root.window.isKeyWindow || self.root.hidden || !chatURL(self.web.URL) || self.web.loading) return;
    NSUInteger generation = self.generation;
    self.read.enabled = NO;
    [self.web evaluateJavaScript:self.script inFrame:nil inContentWorld:WKContentWorld.defaultClientWorld
        completionHandler:^(id value, NSError *error) {
            if (!self.context || self.generation != generation) return;
            if (error || !chatURL(self.web.URL) || ![value isKindOfClass:NSString.class] || ![value length]) {
                self.hint.stringValue = @"未识别到文字。请打开单个会话，或检查网页版登录限制。";
                self.read.enabled = YES;
                return;
            }
            self.hint.stringValue = @"已导入。再次导入请从分身面板打开。";
            [self finish:value];
            [self.owner.window makeKeyAndOrderFront:nil];
        }];
}
- (BOOL)canDraft:(NSUInteger)generation {
    return self.generation == generation && self.root.window && !self.root.hidden &&
        !self.web.loading && chatURL(self.web.URL);
}
- (void)writeDraft {
    NSUInteger generation = self.generation;
    if (![self canDraft:generation] || !self.root.window.isKeyWindow || self.root.window.attachedSheet) return;
    [self.web callAsyncJavaScript:self.draft arguments:@{@"text":NSNull.null} inFrame:nil
        inContentWorld:WKContentWorld.defaultClientWorld completionHandler:^(id name, NSError *error) {
        if (![self canDraft:generation] || !self.root.window.isKeyWindow || self.root.window.attachedSheet) return;
        if (error || ![name isKindOfClass:NSString.class] || ![name length]) {
            self.hint.stringValue = @"请打开一个会话并确认输入框为空。不会覆盖已有草稿。";
            return;
        }
        NSAlert *sheet = [NSAlert new];
        sheet.messageText = @"填入微信草稿";
        sheet.informativeText = [NSString stringWithFormat:@"当前会话：%@\n仅填入输入框，请核对后自行发送。",name];
        NSTextField *field = [[NSTextField alloc] initWithFrame:NSMakeRect(0,0,350,28)];
        field.placeholderString = @"输入草稿（最多 2000 字）";
        sheet.accessoryView = field;
        [sheet addButtonWithTitle:@"填入草稿"];
        [sheet addButtonWithTitle:@"取消"];
        sheet.window.initialFirstResponder = field;
        [sheet beginSheetModalForWindow:self.root.window completionHandler:^(NSModalResponse result) {
            if (result != NSAlertFirstButtonReturn || ![self canDraft:generation]) return;
            NSString *text = field.stringValue;
            if (text.length > 2000 || ![text stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceAndNewlineCharacterSet].length) {
                self.hint.stringValue = @"请输入 1 至 2000 字的草稿。";
                return;
            }
            [self.web callAsyncJavaScript:self.draft arguments:@{@"text":text} inFrame:nil
                inContentWorld:WKContentWorld.defaultClientWorld completionHandler:^(id status, NSError *failure) {
                if (![self canDraft:generation]) return;
                self.hint.stringValue = !failure && [status isEqual:@"filled"]
                    ? @"已填入草稿，请核对会话和内容后手动发送。"
                    : @"未能确认写入，请检查当前会话和输入框。";
            }];
        }];
    }];
}
- (void)setup:(BOOL)embedded {
    NSRect frame = NSMakeRect(0, 0, 1040, 740);
    self.root = [[KWChatSurface alloc] initWithFrame:frame];
    self.root.wantsLayer = YES;
    self.root.layer.masksToBounds = YES;
    if (embedded) {
        self.root.hidden = YES;
        [self.owner addSubview:self.root];
    } else {
        self.window = [[NSWindow alloc] initWithContentRect:frame styleMask:NSWindowStyleMaskTitled|NSWindowStyleMaskResizable|NSWindowStyleMaskClosable backing:NSBackingStoreBuffered defer:NO];
        self.window.releasedWhenClosed = NO;
        self.window.delegate = self;
        self.window.title = @"微信网页版 · Keepwork";
        self.window.contentMinSize = NSMakeSize(820, 500);
        [self.window center];
        self.window.contentView = self.root;
    }
    WKWebViewConfiguration *config = [WKWebViewConfiguration new];
    config.websiteDataStore = chatStore(self.profile);
    if(self.inlineTools){
        KWChatPageObserver *observer=[KWChatPageObserver new];
        observer.chat=self;
        WKContentWorld *world=WKContentWorld.defaultClientWorld;
        [config.userContentController addScriptMessageHandler:observer contentWorld:world name:@"kwChatPage"];
        [config.userContentController addUserScript:[[WKUserScript alloc] initWithSource:self.pageScript
            injectionTime:WKUserScriptInjectionTimeAtDocumentEnd forMainFrameOnly:YES inContentWorld:world]];
    }
    self.web = [[WKWebView alloc] initWithFrame:NSMakeRect(0,0,1040,690) configuration:config];
    self.web.navigationDelegate = self;
    self.web.autoresizingMask = NSViewWidthSizable | NSViewHeightSizable;
    [self.root addSubview:self.web];
    if (self.inlineTools) {
        self.web.frame = self.root.bounds;
        [self prepareLoadingView];
        return;
    }
    self.read = [NSButton buttonWithTitle:@"导入可见文字到分身" target:self action:@selector(readChat)];
    self.read.frame = NSMakeRect(10,698,174,34);
    NSButton *reload = [NSButton buttonWithTitle:@"重新加载" target:self action:@selector(load)];
    reload.frame = NSMakeRect(186,698,100,34);
    NSButton *write = [NSButton buttonWithTitle:@"填入草稿" target:self action:@selector(writeDraft)];
    write.frame = NSMakeRect(288,698,100,34);
    self.hint = [NSTextField labelWithString:@""];
    self.hint.frame = NSMakeRect(398,694,628,40);
    self.hint.autoresizingMask = NSViewWidthSizable;
    for (NSView *item in @[self.read,reload,write,self.hint]) {
        item.autoresizingMask |= NSViewMinYMargin;
        [self.root addSubview:item];
    }
    [self load];
}
@end

@implementation KWChatPageObserver
- (void)userContentController:(WKUserContentController *)controller didReceiveScriptMessage:(WKScriptMessage *)message {
    KWChatWindow *chat=self.chat;
    if(chat && message.webView==chat.web && message.frameInfo.mainFrame && chatURL(message.frameInfo.request.URL)
        && [message.body isKindOfClass:NSString.class])[chat pageState:message.body];
}
@end

void kw_chat_reset(void *raw) {
    KWChatWindow *chat = objc_getAssociatedObject((__bridge id)raw, &chatKey);
    if (chat.window) [chat.window close];
    else if (chat) {
        [chat.root removeFromSuperview];
        [chat dispose];
    }
}

// A main-page reload revokes every action and callback. Keep the live page
// detached until the same origin-scoped profile is presented again.
void kw_chat_detach(void *raw) {
    KWChatWindow *chat = objc_getAssociatedObject((__bridge id)raw, &chatKey);
    if (!chat || chat.window || !chat.profile) { kw_chat_reset(raw); return; }
    cancelChatAction(chat);
    chat.generation++;
    [chat finish:nil];
    chat.session=nil;
    chat.root.hidden=YES;
    [chat.root removeFromSuperview];
}

static void positionChat(KWChatWindow *chat, const char *geometry) {
    NSDictionary *box = [NSJSONSerialization JSONObjectWithData:
        [[NSString stringWithUTF8String:geometry] dataUsingEncoding:NSUTF8StringEncoding] options:0 error:nil];
    NSView *owner = chat.owner;
    CGFloat zoom = [box[@"zoom"] doubleValue];
    NSRect frame = NSMakeRect([box[@"x"] doubleValue]*zoom, [box[@"y"] doubleValue]*zoom,
        [box[@"width"] doubleValue]*zoom, [box[@"height"] doubleValue]*zoom);
    if (!owner.isFlipped) frame.origin.y = NSHeight(owner.bounds) - NSMaxY(frame);
    frame = NSIntersectionRect(frame, owner.bounds);
    if (NSWidth(frame)<300 || NSHeight(frame)<120) {
        if (!chat.background) cancelChatAction(chat);
        NSResponder *first = owner.window.firstResponder;
        if ([first isKindOfClass:NSView.class] && [(NSView *)first isDescendantOf:chat.root])
            [owner.window makeFirstResponder:owner];
        chat.root.hidden = YES;
        return;
    }
    chat.root.frame = frame;
    if([chat.root isKindOfClass:KWChatSurface.class]){
        NSDictionary *menu=box[@"menu"];
        NSRect hole=NSMakeRect([menu[@"x"] doubleValue]*zoom,[menu[@"y"] doubleValue]*zoom,
            [menu[@"width"] doubleValue]*zoom,[menu[@"height"] doubleValue]*zoom);
        if(!owner.isFlipped)hole.origin.y=NSHeight(owner.bounds)-NSMaxY(hole);
        [(KWChatSurface *)chat.root clipMenu:[chat.root convertRect:hole fromView:owner]];
    }
    chat.hint.hidden = NSWidth(frame) < 620;
    chat.web.pageZoom = MAX(0.5, MIN(zoom, NSWidth(frame)/980.0));
    if(chat.inlineTools && chat.root.hidden){
        [chat checkPage];
        [chat.web setNeedsDisplay:YES];
    }
    chat.root.hidden = NO;
}

void kw_chat_open(void *raw, const char *key, const char *script, const char *geometry, const char *profile, const char *draft, const char *pageScript, KWReply reply, void *context) {
    WKWebView *owner = (__bridge WKWebView *)raw;
    if (!owner.window) { reply(context,NULL); return; }
    KWChatWindow *chat = objc_getAssociatedObject(owner, &chatKey);
    NSString *session = [NSString stringWithUTF8String:key];
    if (!script) {
        if (!chat.window && [chat.session isEqual:session]) positionChat(chat, geometry);
        reply(context,NULL);
        return;
    }
    NSUUID *store = profile ? [[NSUUID alloc] initWithUUIDString:[NSString stringWithUTF8String:profile]] : nil;
    if ((store || chat.profile) && ![chat.profile isEqual:store]) {
        kw_chat_reset(raw);
        chat = nil;
    }
    BOOL inlineTools = geometry && [[[NSJSONSerialization JSONObjectWithData:[@(geometry) dataUsingEncoding:NSUTF8StringEncoding] options:0 error:nil] objectForKey:@"inlineTools"] boolValue];
    if (chat && store && chat.inlineTools == inlineTools && geometry && !chat.window) {
        // Session UUIDs rotate on remount. Only the validated profile owns the login.
        chat.session=session;
        if (!chat.root.superview) [owner addSubview:chat.root];
    }
    if (chat.inlineTools != inlineTools || ![chat.session isEqual:session] || (chat.window != nil) != (geometry == NULL)) {
        kw_chat_reset(raw);
        chat = [KWChatWindow new];
        chat.inlineTools = inlineTools;
        chat.owner = owner;
        chat.session = session;
        chat.script = [NSString stringWithUTF8String:script];
        chat.draft = [NSString stringWithUTF8String:draft];
        chat.profile = store;
        chat.pageScript = @(pageScript);
        objc_setAssociatedObject(owner, &chatKey, chat, OBJC_ASSOCIATION_RETAIN_NONATOMIC);
        [chat setup:geometry != NULL];
    }
    cancelChatAction(chat);
    chat.generation++;
    [chat finish:nil];
    chat.reply = reply;
    chat.context = context;
    chat.read.enabled = YES;
    chat.hint.stringValue = chat.web.configuration.websiteDataStore.persistent
        ? @"本机保留网页登录数据。若登录已过期，请重新扫码。"
        : @"临时会话，退出后需重新登录。";
    if (geometry) positionChat(chat, geometry);
    if(inlineTools && !chat.web.URL && !chat.web.loading)[chat load];
    if(!geometry)[chat.window makeKeyAndOrderFront:nil];
}

static void cancelChatAction(KWChatWindow *chat) {
    chat.actionSerial++;
    if (chat.background) {
        chat.background=NO;
        if (@available(macOS 14.0,*)) {
            chat.web.configuration.preferences.inactiveSchedulingPolicy=WKInactiveSchedulingPolicyThrottle;
        }
    }
    [chat.web evaluateJavaScript:@"delete globalThis.kwManual; globalThis.kwBackground?.dispose(); globalThis.kwTarget?.observer?.disconnect(); delete globalThis.kwTarget" inFrame:nil
        inContentWorld:WKContentWorld.defaultClientWorld completionHandler:nil];
}

// Only the fixed action script compiled into the desktop runs in the isolated world.
// The composer click opens a read-only discussion. Sending still requires native confirmation.
void kw_chat_action(void *raw, const char *key, const char *json, const char *source, KWReply reply, void *context) {
    KWChatWindow *chat = objc_getAssociatedObject((__bridge id)raw, &chatKey);
    if (!chat || chat.window || ![chat.session isEqual:@(key)]) { reply(context,"closed"); return; }
    NSDictionary *args = [NSJSONSerialization JSONObjectWithData:[@(json) dataUsingEncoding:NSUTF8StringEncoding] options:0 error:nil];
    NSString *op = args[@"op"], *body = args[@"text"], *script = @(source);
    if ([op isEqual:@"login-state"]) {
        reply(context,chat.inlineTools && chat.online && chatURL(chat.web.URL)?"online":"offline");
        return;
    }
    if ([op isEqual:@"stop"]) { cancelChatAction(chat); reply(context,"stopped"); return; }
    NSWindow *window = chat.root.window;
    BOOL starting=[op isEqual:@"allowlist"];
    BOOL continuing=[op isEqual:@"background-next"] || [op isEqual:@"background-wait"] || [op isEqual:@"background-deliver"] || [op isEqual:@"background-skip"];
    if (starting || continuing) {
        if (!chat.inlineTools || !chatURL(chat.web.URL) || chat.web.loading ||
            (continuing && !chat.background) ||
            (starting && (!window.isKeyWindow || chat.root.hidden || window.attachedSheet))) {
            reply(context,"closed"); return;
        }
        if (starting) cancelChatAction(chat);
        NSUInteger serial=chat.actionSerial;
        void (^run)(void)=^{
            if (serial!=chat.actionSerial || !chatURL(chat.web.URL) ||
                (starting && chat.root.hidden) || (continuing && !chat.background)) {
                reply(context,"closed"); return;
            }
            [chat.web callAsyncJavaScript:script arguments:args inFrame:nil
                inContentWorld:WKContentWorld.defaultClientWorld completionHandler:^(id value,NSError *failure) {
                if (serial!=chat.actionSerial || failure || ![value isKindOfClass:NSString.class]) {
                    reply(context,"unknown"); return;
                }
                if (starting && [value isEqual:@"watching"]) {
                    chat.background=YES;
                    if (@available(macOS 14.0,*)) {
                        chat.web.configuration.preferences.inactiveSchedulingPolicy=WKInactiveSchedulingPolicyNone;
                    }
                }
                reply(context,[value UTF8String]);
            }];
        };
        if (continuing) { run(); return; }
        NSAlert *alert=[NSAlert new];
        alert.messageText=@"开启微信白名单自动回复？";
        alert.informativeText=[NSString stringWithFormat:
            @"仅回复以下会话，请核对名称：\n%@\n\n每次授权最多自动发送 5 条，间隔至少 15 秒。切换会话或离开微信页面后仍会运行。打开未读会话可能清除未读标记。新文字消息及最近最多 8 条上下文将交给所选分身和模型，生成后自动发送。点击停止或退出 AIChat 即结束。\n%@",[args[@"allowlist"] componentsJoinedByString:@"\n"],body];
        [alert addButtonWithTitle:@"开启后台回复"];
        [alert addButtonWithTitle:@"取消"];
        [alert beginSheetModalForWindow:window completionHandler:^(NSModalResponse result){
            if (result==NSAlertFirstButtonReturn) run();
            else reply(context,"cancel");
        }];
        return;
    }
    if (chat.background) { reply(context,"busy"); return; }
    if (!window.isKeyWindow || chat.root.hidden || window.attachedSheet) { reply(context,"closed"); return; }
    if ([op isEqual:@"reload"]) { [chat refreshPage]; reply(context,"reload"); return; }
    NSUInteger generation = chat.generation;
    if (![chat canDraft:generation]) { reply(context,"closed"); return; }
    NSUInteger serial = ++chat.actionSerial;
    BOOL (^active)(void) = ^BOOL{ return serial==chat.actionSerial && [chat canDraft:generation]; };
    if([op isEqual:@"current-chat"] || [op isEqual:@"open-chat"]){
        if(!chat.inlineTools){reply(context,"unsupported");return;}
        [chat.web callAsyncJavaScript:script arguments:args inFrame:nil
            inContentWorld:WKContentWorld.defaultClientWorld completionHandler:^(id value,NSError *failure){
            if(!active() || failure || ![value isKindOfClass:NSString.class] ||
                (![value hasPrefix:@"contact:"] && ![value isEqual:@"draft"] && ![value isEqual:@"ambiguous"])){
                reply(context,"changed");return;
            }
            reply(context,[value UTF8String]);
        }];
        return;
    }
    BOOL sending=[op isEqual:@"send-to"] || [op isEqual:@"test"], scanning=[op isEqual:@"read-all"];
    if(sending || scanning){
        if(!chat.inlineTools){
            reply(context,"unsupported");return;
        }
        NSAlert *alert=[NSAlert new];
        alert.messageText=sending?@"切换微信会话并发送？":@"逐个打开微信会话？";
        alert.informativeText=sending?[NSString stringWithFormat:@"会话：%@\n发送原文：%@",args[@"recipient"],body]:
            @"打开已加载的会话可能清除未读标记。仅在本机预览文字，最多 15 个会话、60 秒或 10 万字。";
        [alert addButtonWithTitle:sending?@"发送":@"读取"];
        [alert addButtonWithTitle:@"取消"];
        [alert beginSheetModalForWindow:window completionHandler:^(NSModalResponse result){
            if(result!=NSAlertFirstButtonReturn || !active()){reply(context,"cancel");return;}
            [chat.web callAsyncJavaScript:script arguments:args inFrame:nil
                inContentWorld:WKContentWorld.defaultClientWorld completionHandler:^(id value,NSError *failure){
                if(!active() || failure || ![value isKindOfClass:NSString.class]){reply(context,"unknown");return;}
                reply(context,[value UTF8String]);
            }];
        }];
        return;
    }
    // Discussion pins the visible conversation and returns a review-only ticket.
    // It cannot be consumed by the direct delivery continuation.
    if ([op isEqual:@"discuss"] || [op isEqual:@"next"] || [op isEqual:@"deliver"]) {
        [chat.web callAsyncJavaScript:script arguments:args inFrame:nil
            inContentWorld:WKContentWorld.defaultClientWorld completionHandler:^(id value,NSError *failure) {
            if (!active() || failure || ![value isKindOfClass:NSString.class]) { reply(context,"unknown"); return; }
            reply(context,[value UTF8String]);
        }];
        return;
    }
    BOOL reviewing=[op isEqual:@"review-send"];
    NSDictionary *probe=reviewing ? @{@"op":@"review-target",@"ticket":args[@"ticket"]} : @{@"op":@"probe"};
    [chat.web callAsyncJavaScript:script arguments:probe inFrame:nil
        inContentWorld:WKContentWorld.defaultClientWorld completionHandler:^(id title,NSError *error) {
        if (!active() || error || ![title isKindOfClass:NSString.class] || ![title length] ||
            !window.isKeyWindow || window.attachedSheet) { reply(context,reviewing?"changed":"closed"); return; }
        if ([op isEqual:@"test"] && ![title isEqual:@"文件传输助手"]) { reply(context,"wrong"); return; }
        BOOL reading = [op isEqual:@"read"], automatic = [op isEqual:@"auto"];
        NSAlert *alert = [NSAlert new];
        alert.messageText = reading ? @"读取当前会话" : automatic ? @"开启单次自动回复" : @"确认发送微信";
        NSString *hint = reading ? @"将最多 20 条可见文字导入左侧预览。" :
            automatic ? @"5 分钟内收到下一条新文字消息时自动回复一次。切换会话即停止。" : @"将向此会话发送以下文字。";
        if ([op isEqual:@"watch"]) {
            alert.messageText = @"开启分身自动回复";
            hint = @"保持此会话打开。每当收到新文字时，将最近最多 8 条文字交给所选分身和模型，自动生成并发送回复，直到停止或切换会话。";
        } else if ([op isEqual:@"compose"]) {
            alert.messageText = @"分身直接回复";
            hint = @"将最近最多 8 条文字交给所选分身和模型，生成并发送一条回复。";
        }
        alert.informativeText = [NSString stringWithFormat:@"会话：%@\n%@\n%@",title,hint,body];
        [alert addButtonWithTitle:reading ? @"读取" : (automatic || [op isEqual:@"watch"]) ? @"开启" : @"发送"];
        [alert addButtonWithTitle:@"取消"];
        [alert beginSheetModalForWindow:window completionHandler:^(NSModalResponse result) {
            if (result != NSAlertFirstButtonReturn || !active()) { reply(context,"cancel"); return; }
            NSString *code = reading ? [NSString stringWithFormat:@"const check=await(async()=>{%@})(); if(check!=='ready')return 'changed'; const value=%@;return value?'preview:'+value:'empty';",script,chat.script] : script;
            [chat.web callAsyncJavaScript:code arguments:args inFrame:nil
                inContentWorld:WKContentWorld.defaultClientWorld completionHandler:^(id value,NSError *failure) {
                if (!active() || failure || ![value isKindOfClass:NSString.class]) { reply(context,"unknown"); return; }
                reply(context,[value UTF8String]);
            }];
        }];
    }];
}
