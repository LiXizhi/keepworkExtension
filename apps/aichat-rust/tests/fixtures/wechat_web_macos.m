#import "../../src-tauri/src/wechat_web_macos.m"

// Run native startup without ever navigating away from the loopback fixture.
@interface LocalChat : KWChatWindow
@property(nonatomic) NSUInteger loads;
@end
@implementation LocalChat
- (void)load { self.loads++; }
@end

@interface FixturePageObserver : NSObject <WKScriptMessageHandler>
@property(nonatomic,copy) NSString *state;
@end

@implementation FixturePageObserver
- (void)userContentController:(WKUserContentController *)controller didReceiveScriptMessage:(WKScriptMessage *)message {
    assert(message.frameInfo.mainFrame && [message.body isKindOfClass:NSString.class]);
    self.state = message.body;
}
@end

static void ignored(void *context, const char *text) {}
static void waitFor(BOOL (^condition)(void)) {
    NSDate *deadline = [NSDate dateWithTimeIntervalSinceNow:10];
    while (!condition() && deadline.timeIntervalSinceNow > 0) {
        NSEvent *event = [NSApp nextEventMatchingMask:NSEventMaskAny untilDate:[NSDate dateWithTimeIntervalSinceNow:0.02] inMode:NSDefaultRunLoopMode dequeue:YES];
        if (event) [NSApp sendEvent:event];
    }
    assert(condition());
}
static id run(WKWebView *web, NSString *script, NSDictionary *args) {
    __block id output;
    __block BOOL done = NO;
    [web callAsyncJavaScript:script arguments:args inFrame:nil inContentWorld:WKContentWorld.defaultClientWorld
        completionHandler:^(id value, NSError *error) {
            if (error) NSLog(@"fixture error %@",error);
            assert(!error);
            output = value;
            done = YES;
        }];
    waitFor(^BOOL{ return done; });
    return output;
}
static NSString *source(NSString *file, NSString *origin) {
    NSString *script = [NSString stringWithContentsOfFile:file encoding:NSUTF8StringEncoding error:nil];
    assert(script);
    // Shorten the fixed waits only in this isolated local fixture.
    script=[script stringByReplacingOccurrencesOfString:@"clickInterval=3000, replyInterval=15000" withString:@"clickInterval=30, replyInterval=60"];
    script=[script stringByReplacingOccurrencesOfString:@"performance.now()+3000" withString:@"performance.now()+30"];
    return [script stringByReplacingOccurrencesOfString:@"https://web.wechat.com" withString:origin];
}
int main(int argc,const char **argv) {
    @autoreleasepool {
        [NSApplication sharedApplication];
        [NSApp setActivationPolicy:NSApplicationActivationPolicyAccessory];
        [NSApp finishLaunching];
        NSUUID *profile = [[NSUUID alloc] initWithUUIDString:@(argv[1])];
        NSString *origin = @(argv[2]), *mode = @(argv[3]);
        assert(profile && [origin hasPrefix:@"http://127.0.0.1:"]);
        if (@available(macOS 14.0,*)) {
            if ([mode isEqual:@"remove"]) {
                WKWebView *bootstrap = [[WKWebView alloc] initWithFrame:NSZeroRect];
                assert(bootstrap);
                __block BOOL done = NO;
                [WKWebsiteDataStore removeDataStoreForIdentifier:profile completionHandler:^(NSError *e){
                    assert(!e); done=YES;
                }];
                waitFor(^BOOL{ return done; });
                return 0;
            }
        } else return 0;
        WKWebViewConfiguration *config = [WKWebViewConfiguration new];
        config.websiteDataStore = chatStore(profile);
        FixturePageObserver *pageObserver = [FixturePageObserver new];
        [config.userContentController addScriptMessageHandler:pageObserver
            contentWorld:WKContentWorld.defaultClientWorld name:@"kwChatPage"];
        if (@available(macOS 14.0,*)) config.preferences.inactiveSchedulingPolicy=WKInactiveSchedulingPolicyNone;
        assert(config.websiteDataStore.persistent && !chatStore(nil).persistent);
        WKWebView *web = [[WKWebView alloc] initWithFrame:NSMakeRect(0,0,1024,720) configuration:config];
        NSWindow *window = [[NSWindow alloc] initWithContentRect:web.frame styleMask:NSWindowStyleMaskBorderless backing:NSBackingStoreBuffered defer:NO];
        window.contentView=web;
        [window orderFrontRegardless];
        [web loadRequest:[NSURLRequest requestWithURL:[NSURL URLWithString:origin]]];
        waitFor(^BOOL{ return web.URL && !web.loading; });
        if ([mode isEqual:@"write"]) {
            NSString *read = source(@"src-tauri/src/wechat_web.js",origin);
            NSString *draft = source(@"src-tauri/src/wechat_draft.js",origin);
            assert([run(web, [@"return " stringByAppendingString:read], @{}) isEqual:@"Fixture\n\n你好"]);
            assert([run(web,draft,@{@"text":NSNull.null}) isEqual:@"Fixture"]);
            run(web,@"document.querySelector('.title_name').innerText='Other'",@{});
            assert([run(web,draft,@{@"text":@"Wrong chat"}) isEqual:@""]);
            assert([run(web,draft,@{@"text":NSNull.null}) isEqual:@"Other"]);
            assert([run(web,draft,@{@"text":@"测试 <b>文字</b>"}) isEqual:@"filled"]);
            assert([run(web,draft,@{@"text":NSNull.null}) isEqual:@""]);
            assert([run(web,@"return document.querySelector('#editArea').innerText",@{}) isEqual:@"测试 <b>文字</b>"]);
            NSString *action=source(@"src-tauri/src/wechat_action.js",origin);
            NSDictionary *probe=@{@"op":@"probe"};
            assert([run(web,action,probe) isEqual:@"Other"]);
            assert([run(web,action,@{@"op":@"send",@"text":@"x"}) isEqual:@"draft"]);
            run(web,@"document.querySelector('#editArea').replaceChildren()",@{});
            assert([run(web,action,@{@"op":@"test",@"text":@"test"}) isEqual:@"wrong"]);
            run(web,@"document.querySelector('.title_name').innerText='文件传输助手'",@{});
            assert([run(web,action,@{@"op":@"send",@"text":@"x"}) isEqual:@"changed"]);
            assert([run(web,action,probe) isEqual:@"文件传输助手"]);
            assert([run(web,action,@{@"op":@"test",@"text":@"AIChat 微信收发测试"}) isEqual:@"echo"]);
            assert([run(web,action,probe) isEqual:@"文件传输助手"]);
            NSString *incoming=@"setTimeout(()=>{const msg=document.querySelector('.message').cloneNode(true); msg.dataset.msgid='3';document.querySelector('.chat_bd').append(msg);},200);";
            assert([run(web,[incoming stringByAppendingString:action],@{@"op":@"auto",@"text":@"收到"}) isEqual:@"echo"]);
            assert([run(web,@"return document.querySelectorAll('.bubble.right').length",@{}) integerValue]==2);
            assert([run(web,action,probe) isEqual:@"文件传输助手"]);
            // A trusted discussion click can start a new conversation without an existing bubble.
            run(web,@"const chat=document.querySelector('.chat_bd');globalThis.savedMessages=[...chat.children];chat.replaceChildren('暂时没有新消息')",@{});
            NSString *first=run(web,action,@{@"op":@"discuss"});
            assert([first hasPrefix:@"messages:"]);
            NSDictionary *initial=[NSJSONSerialization JSONObjectWithData:[[first substringFromIndex:9] dataUsingEncoding:NSUTF8StringEncoding] options:0 error:nil];
            assert([initial[@"messages"] count]==0 && [initial[@"ticket"] length]);
            NSDictionary *firstSend=@{@"op":@"review-send",@"ticket":initial[@"ticket"],@"text":@"first message"};
            assert([run(web,action,firstSend) isEqual:@"echo"]);
            assert([run(web,action,firstSend) isEqual:@"changed"]);
            run(web,@"document.querySelector('.chat_bd').replaceChildren('暂时没有新消息')",@{});
            first=run(web,action,@{@"op":@"discuss"});
            initial=[NSJSONSerialization JSONObjectWithData:[[first substringFromIndex:9] dataUsingEncoding:NSUTF8StringEncoding] options:0 error:nil];
            run(web,@"document.querySelector('.chat_bd').replaceChildren(...globalThis.savedMessages)",@{});
            NSDictionary *stale=@{@"op":@"review-send",@"ticket":initial[@"ticket"],@"text":@"stale"};
            assert([run(web,action,stale) isEqual:@"changed"]);
            NSString *draftBatch=run(web,action,@{@"op":@"discuss"});
            assert([draftBatch hasPrefix:@"messages:"]);
            NSDictionary *review=[NSJSONSerialization JSONObjectWithData:[[draftBatch substringFromIndex:9] dataUsingEncoding:NSUTF8StringEncoding] options:0 error:nil];
            NSMutableDictionary *approval=[@{@"op":@"deliver",@"ticket":review[@"ticket"],@"text":@"edited"} mutableCopy];
            assert([run(web,action,approval) isEqual:@"changed"]);
            assert([run(web,@"return document.querySelectorAll('.bubble.right').length",@{}) integerValue]==2);
            approval[@"op"]=@"review-target";
            assert([run(web,action,approval) isEqual:@"文件传输助手"]);
            approval[@"op"]=@"review-send";
            assert([run(web,action,approval) isEqual:@"echo"]);
            assert([run(web,action,approval) isEqual:@"changed"]);
            assert([run(web,action,probe) isEqual:@"文件传输助手"]);
            NSDictionary *next=@{@"op":@"next",@"text":@""};
            assert([run(web,action,next) isEqual:@"changed"]);
            assert([run(web,action,@{@"op":@"watch",@"text":@"@Fixture"}) isEqual:@"watching"]);
            assert([run(web,action,next) isEqual:@"idle"]);
            for (int turn=1; turn<=2; turn++) {
                run(web,@"const msg=document.querySelector('.message').cloneNode(true);msg.dataset.msgid=crypto.randomUUID();document.querySelector('.chat_bd').append(msg)",@{});
                NSString *result=run(web,action,next);
                assert([result hasPrefix:@"messages:"]);
                NSDictionary *batch=[NSJSONSerialization JSONObjectWithData:[[result substringFromIndex:9] dataUsingEncoding:NSUTF8StringEncoding] options:0 error:nil];
                assert([batch[@"messages"] count] <= 8 && [[batch[@"messages"] lastObject][@"direction"] isEqual:@"in"]);
                NSDictionary *deliver=@{@"op":@"deliver",@"ticket":batch[@"ticket"],@"text":[NSString stringWithFormat:@"回复 %d",turn]};
                assert([run(web,action,deliver) isEqual:@"echo"]);
                assert([run(web,action,deliver) isEqual:@"changed"]);
                assert([run(web,action,next) isEqual:@"idle"]);
            }
            run(web,@"document.querySelector('.title_name').innerText='Other'",@{});
            assert([run(web,action,next) isEqual:@"changed"]);
            // Keep a separate message list per chat, with unread badges on inactive rows.
            run(web,@"const list=document.querySelector('.chat_list');"
                "list.innerHTML='<div class=chat_item><span class=nickname>A</span><span class=msg>A0</span></div><div class=chat_item><span class=nickname>B</span><span class=msg>B0</span><i class=unread>1</i></div>';"
                "document.body.insertAdjacentHTML('afterbegin','<div class=header><div class=nickname><span class=display_name>Local</span></div></div>');"
                "const body=document.querySelector('.chat_bd'), example=document.querySelector('.message').cloneNode(true);"
                "for(const row of list.children){row.historyNodes=[example.cloneNode(true)];row.historyNodes[0].querySelector('.plain').innerText=row.querySelector('.msg').innerText;"
                "row.addEventListener('click',()=>{const old=document.querySelector('.chat_item.active');if(old){old.historyNodes=[...body.children];old.classList.remove('active');}"
                "row.classList.add('active');row.querySelector('i')?.remove();document.querySelector('.title_name').innerText=row.querySelector('.nickname').innerText;body.replaceChildren(...row.historyNodes);});}"
                "list.firstChild.click();globalThis.arrival=(row,value)=>{const msg=example.cloneNode(true);msg.dataset.msgid=crypto.randomUUID();msg.querySelector('.plain').innerText=value;row.querySelector('.msg').innerText=value;"
                "if(row.classList.contains('active'))body.append(msg);else{row.historyNodes.push(msg);row.querySelector('i')?.remove();row.insertAdjacentHTML('beforeend','<i class=unread>2</i>');}}",@{});
            NSString *bg=source(@"src-tauri/src/wechat_background.js",origin);
            NSString *monitor=source(@"src-tauri/src/wechat_page.js",origin);
            run(web,monitor,@{});
            waitFor(^BOOL{ return [pageObserver.state isEqual:@"online"]; });
            run(web,@"document.body.insertAdjacentHTML('beforeend','<div class=login_box><button class=tip>Scan</button></div>')",@{});
            waitFor(^BOOL{ return [pageObserver.state isEqual:@"offline"]; });
            run(web,@"document.querySelector('.login_box').remove()",@{});
            waitFor(^BOOL{ return [pageObserver.state isEqual:@"online"]; });
            run(web,@"document.body.style.display='none'",@{});
            waitFor(^BOOL{ return [pageObserver.state isEqual:@"blank"]; });
            run(web,@"document.body.style.display=''",@{});
            waitFor(^BOOL{ return [pageObserver.state isEqual:@"online"]; });
            run(web,@"document.body.insertAdjacentHTML('beforeend','<div role=dialog>Verify</div>')",@{});
            assert([run(web,bg,@{@"op":@"read-all"}) isEqual:@"paused"]);
            run(web,@"document.querySelector('[role=dialog]').remove()",@{});
            NSString *preview=run(web,bg,@{@"op":@"read-all"});
            assert([preview containsString:@"A0"] && [preview containsString:@"B0"]);
            assert([run(web,@"return document.querySelector('.title_name').innerText",@{}) isEqual:@"A"]);
            NSDictionary *target=@{@"op":@"send-to",@"recipient":@"B",@"text":@"fixture reply"};
            run(web,@"const list=document.querySelector('.chat_list');list.append(list.lastChild.cloneNode(true))",@{});
            assert([run(web,bg,target) isEqual:@"ambiguous"]);
            run(web,@"document.querySelector('.chat_list').lastChild.remove()",@{});
            assert([run(web,bg,target) isEqual:@"echo"]);
            assert([run(web,@"return document.querySelector('.chat_list').lastChild.historyNodes.at(-1).innerText",@{}) isEqual:@"fixture reply"]);
            assert([run(web,@"return document.querySelector('.title_name').innerText",@{}) isEqual:@"A"]);
            assert([run(web,bg,@{@"op":@"current-chat"}) hasPrefix:@"contact:"]);
            run(web,@"document.querySelector('.chat_list').lastChild.querySelector('.nickname').innerText='文件传输助手'",@{});
            NSDictionary *testHelper=@{@"op":@"test",@"recipient":@"文件传输助手",@"text":@"AIChat 微信收发测试"};
            assert([run(web,bg,testHelper) isEqual:@"echo"]);
            assert([run(web,@"return document.querySelector('.title_name').innerText",@{}) isEqual:@"文件传输助手"]);
            assert([run(web,@"return document.querySelector('.chat_bd').lastChild.querySelector('.plain').innerText.trim()",@{}) isEqual:@"AIChat 微信收发测试"]);
            NSDictionary *openA=@{@"op":@"open-chat",@"recipient":@"A"};
            assert([run(web,bg,openA) hasPrefix:@"contact:"]);
            assert([run(web,@"return document.querySelector('.title_name').innerText",@{}) isEqual:@"A"]);
            run(web,@"document.querySelector('.chat_list').lastChild.querySelector('.nickname').innerText='B'",@{});
            NSDictionary *poll=@{@"op":@"background-next"};
            assert([run(web,bg,poll) isEqual:@"closed"]);
            assert([run(web,bg,@{@"op":@"background"}) isEqual:@"closed"]);
            assert([run(web,bg,@{@"op":@"allowlist",@"allowlist":@[]}) isEqual:@"ambiguous"]);
            assert([run(web,bg,@{@"op":@"allowlist",@"allowlist":@[@"missing"]}) isEqual:@"ambiguous"]);
            NSDictionary *onlyA=@{@"op":@"allowlist",@"allowlist":@[@"A"]};
            assert([run(web,bg,onlyA) isEqual:@"watching"]);
            run(web,@"arrival(document.querySelector('.chat_list').lastChild,'private')",@{});
            assert([run(web,bg,poll) isEqual:@"idle"]);
            assert([run(web,@"return !!document.querySelector('.chat_list .unread')",@{}) boolValue]);
            run(web,@"const list=document.querySelector('.chat_list');list.append(list.firstChild.cloneNode(true))",@{});
            assert([run(web,bg,poll) isEqual:@"changed"]);
            assert([run(web,bg,onlyA) isEqual:@"ambiguous"]);
            run(web,@"document.querySelector('.chat_list').lastChild.remove()",@{});
            assert(([run(web,bg,@{@"op":@"allowlist",@"allowlist":@[@"A",@"B"]}) isEqual:@"watching"]));
            assert([run(web,bg,poll) isEqual:@"idle"]);
            NSDictionary *waitForMessage=@{@"op":@"background-wait"};
            web.hidden=YES;
            run(web,@"await new Promise(r=>setTimeout(r,350));",@{});
            assert([pageObserver.state isEqual:@"online"]);
            for (int turn=0; turn<2; turn++){
                NSString *row=turn==0?@"lastChild":@"firstChild";
                run(web,[NSString stringWithFormat:@"setTimeout(()=>arrival(document.querySelector('.chat_list').%@,'incoming%d'),200)",row,turn],@{});
                NSString *result=run(web,bg,waitForMessage);
                assert([result hasPrefix:@"messages:"]);
                NSDictionary *batch=[NSJSONSerialization JSONObjectWithData:[[result substringFromIndex:9] dataUsingEncoding:NSUTF8StringEncoding] options:0 error:nil];
                assert(([[[batch[@"messages"] lastObject] objectForKey:@"text"] isEqual:[NSString stringWithFormat:@"incoming%d",turn]]));
                NSDictionary *deliver=@{@"op":@"background-deliver",@"text":@"reply",@"ticket":batch[@"ticket"]};
                NSString *response=run(web,bg,deliver);
                assert([response isEqual:@"echo"]);
                assert([run(web,bg,deliver) isEqual:@"changed"]);
                assert([run(web,bg,poll) isEqual:@"idle"]);
                assert([run(web,@"return document.querySelector('.title_name').innerText",@{}) isEqual:@"A"]);
            }
            run(web,@"setTimeout(()=>globalThis.kwBackground.dispose(),150)",@{});
            assert([run(web,bg,waitForMessage) isEqual:@"closed"]);
            assert([run(web,bg,onlyA) isEqual:@"watching"]);
            run(web,@"globalThis.kwBackground.sent=5",@{});
            assert([run(web,bg,poll) isEqual:@"limit"]);
            run(web,@"document.querySelector('.header').remove()",@{});
            waitFor(^BOOL{ return [pageObserver.state isEqual:@"offline"]; });
            assert([run(web,bg,poll) isEqual:@"closed"]);
            run(web,@"localStorage.setItem('fixture','persisted');document.cookie='temporary=1; Path=/';document.cookie='durable=1; Max-Age=3600; Path=/'",@{});
            assert([run(web,@"return document.cookie.includes('temporary=1')",@{}) boolValue]);
            // Rebind the existing local fixture as an inline view without navigating to a live site.
            WKWebView *owner=[[WKWebView alloc] initWithFrame:web.frame];
            window.contentView=owner;
            KWChatSurface *layer=[[KWChatSurface alloc] initWithFrame:NSMakeRect(10,20,400,300)];
            layer.wantsLayer=YES;
            [owner addSubview:layer];
            [layer clipMenu:NSMakeRect(100,0,250,100)];
            assert(layer.layer.mask && ![layer hitTest:[layer convertPoint:NSMakePoint(110,20) toView:owner]]);
            assert([layer hitTest:NSMakePoint(50,60)]);
            [layer clipMenu:NSZeroRect];
            assert(!layer.layer.mask && [layer hitTest:[layer convertPoint:NSMakePoint(110,20) toView:owner]]);
            [layer removeFromSuperview];
            [owner addSubview:web];
            KWChatWindow *surface=[KWChatWindow new];
            surface.root=web;
            surface.web=web;
            surface.owner=owner;
            surface.session=@"old";
            surface.inlineTools=YES;
            surface.profile=profile;
            objc_setAssociatedObject(owner,&chatKey,surface,OBJC_ASSOCIATION_RETAIN_NONATOMIC);
            void *raw=(__bridge void *)owner;
            kw_chat_detach(raw);
            assert(!web.superview && !surface.session);
            kw_chat_open(raw,"new","","{\"inlineTools\":true,\"x\":0,\"y\":0,\"width\":900,\"height\":600,\"zoom\":1}",profile.UUIDString.UTF8String,"","",ignored,raw);
            assert(web.superview==owner && !web.hidden && surface.web==web && [surface.session isEqual:@"new"]);
            assert([run(web,@"return document.cookie.includes('temporary=1')",@{}) boolValue]);
            kw_chat_reset(raw);
        } else {
            if([mode isEqual:@"read"]){
                LocalChat *chat=[LocalChat new];
                chat.owner=web;
                chat.profile=profile;
                chat.pageScript=source(@"src-tauri/src/wechat_page.js",origin);
                chat.inlineTools=YES;
                [chat setup:YES];
                chat.root.hidden=NO;
                WKWebView *original=chat.web;
                original.pageZoom=0.85;
                [chat.root layoutSubtreeIfNeeded];
                assert(fabs(NSMidX(chat.loadingView.frame)-NSMidX(chat.root.bounds))<2);
                assert(fabs(NSMidY(chat.loadingView.frame)-NSMidY(chat.root.bounds))<2);
                assert(!chat.loadingView.hidden && [chat.loadingLabel.stringValue containsString:@"正在加载"]);
                NSButton *refresh=chat.loadingView.arrangedSubviews.lastObject;
                assert([refresh.title isEqual:@"刷新"]);
                [refresh performClick:nil];
                assert(chat.loads==1 && chat.web!=original && !original.superview && !original.navigationDelegate);
                assert(chat.web.superview==chat.root && chat.root.subviews.lastObject==chat.loadingView);
                assert(fabs(chat.web.pageZoom-0.85)<0.001);
                // Load the loopback fixture only. The production origin check still rejects its messages.
                chat.web.navigationDelegate=nil;
                [chat.web loadRequest:[NSURLRequest requestWithURL:[NSURL URLWithString:origin]]];
                waitFor(^BOOL{ return chat.web.URL && !chat.web.loading; });
                assert([run(chat.web,@"return localStorage.getItem('fixture')",@{}) isEqual:@"persisted"]);
                assert([run(chat.web,@"return globalThis.kwPageState()",@{}) isEqual:@"offline"]);
                chat.web.navigationDelegate=chat;
                [chat pageState:@"online"];
                assert(chat.online && chat.loadingView.hidden);
                [chat pageState:@"blank"];
                assert(!chat.online && !chat.loadingView.hidden);
                [chat webViewWebContentProcessDidTerminate:chat.web];
                [chat webViewWebContentProcessDidTerminate:chat.web];
                assert(chat.loads==2 && [chat.loadingLabel.stringValue containsString:@"重试"]);
                [refresh performClick:nil];
                NSError *failure=[NSError errorWithDomain:NSURLErrorDomain code:NSURLErrorTimedOut userInfo:nil];
                [chat webView:chat.web didFailProvisionalNavigation:nil withError:failure];
                assert(chat.loads==3 && [chat.loadingLabel.stringValue containsString:@"-1001"]);
                [chat pageState:@"offline"];
                assert(chat.loadingView.hidden);
                [chat dispose];
            }
            id marker = run(web,@"return localStorage.getItem('fixture') || ''",@{});
            assert([marker isEqual:[mode isEqual:@"read"] ? @"persisted" : @""]);
            BOOL durable=[run(web,@"return document.cookie.includes('durable=1')",@{}) boolValue];
            BOOL temporary=[run(web,@"return document.cookie.includes('temporary=1')",@{}) boolValue];
            printf("Local fixture after launch: durable=%d temporary=%d\n",durable,temporary);
            assert(durable==[mode isEqual:@"read"]);
        }
    }
    return 0;
}
