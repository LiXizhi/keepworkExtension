#!/usr/bin/env python3
"""Offline UI scheduling checks. Run with python3 scripts/check-web-retirement.py."""
import os
from pathlib import Path
import subprocess
import tempfile

root = Path(__file__).resolve().parents[1]
java = root / 'cloud/src/main/java/com/keepwork/mobile'
src = (java / 'MainActivity.java').read_text()
jdk = Path(os.environ.get('JAVA_HOME',root / '.toolchains/jdk-17.0.21+9/Contents/Home'))/'bin'
def block(start, stop):
    return src[src.index(start):src.index(stop,src.index(start))]
methods = block('    private void retireWebMicrophone()', '    @SuppressLint("SetJavaScriptEnabled")')
methods += block('    void startStageVoice(', '    private void openRealtimeVoice()')
grant = block('                if (!webMicGranted) webMicIdentity', '                request.grant') if 'if (!webMicGranted) webMicIdentity' in src else 'webMicGranted = true;'
navigate = block('                ++document;', '                login.navigate();')
commit = block('            @Override public void onPageCommitVisible', '            @Override public void onPageFinished')
commit = commit[commit.index('                releaseWebMicrophone();'):commit.rindex('            }')]
ready = block('                    restoreChatDraft(url', '                    chat.setVisibility(View.VISIBLE);')
harness = r'''
package com.keepwork.mobile;
import java.util.*;
import java.util.function.Consumer;
public class Replay {
 static final String ROOT="https://local.invalid/chat", TEST="\"draft 🌿\"";
 static class BuildConfig { static final String CHAT_ORIGIN="https://local.invalid"; }
 static class JSONObject { static String quote(String s){return "\""+s+"\"";} }
 static class Page {
   String url=ROOT;
   Deque<Consumer<String>> queue=new ArrayDeque<>();
   int reloads;
   String restore,read;
   Deque<Runnable> delayed=new ArrayDeque<>();
   void postDelayed(Runnable r,long delay){if(delay<=0||!delayed.isEmpty())throw new AssertionError();delayed.add(r);}
   void tick(){if(!delayed.isEmpty())delayed.remove().run();}
   String getUrl(){return url;}
   void reload(){reloads++;}
   void evaluateJavascript(String js,Consumer<String> cb){if(cb!=null){read=js;queue.add(cb);}else restore=js;}
   void answer(String v){queue.remove().accept(v);}
 }
 static class Clock {
   Runnable pending;
   void postDelayed(Runnable r,long delay){if(pending!=null||delay<=0||delay>1500)throw new AssertionError();pending=r;}
   void removeCallbacks(Runnable r){if(r==pending)pending=null;}
 }
 final Clock root=new Clock();
 final Page chat=new Page();
 long document=1;
 static class DoubaoRealtimeClient {
   static DoubaoRealtimeClient activeAuthProvider(){return new DoubaoRealtimeClient();}
   String providerId(){return "test";}
 }

 String webMicIdentity, identity="a",webMicOwner="web",pendingChatDraftJson,pendingChatUrl,pendingChatIdentity;
 boolean webMicGranted,retiringWebMic,dead;
 boolean trustedChatDocument(String url){return ROOT.equals(url)||url.startsWith(ROOT+"#")||url.startsWith(ROOT+"?");}
 boolean isDestroyed(){return dead;}
 String chatIdentity(){return ConversationTimeline.digest("test",identity);}
 final class CompanionSession {
   String key="a"; CompanionSession target=this;
   int starts, denials;
   long selection=1; long selectionEpoch(){return selection;}
   boolean currentSelection(long e,String t){return e==selection&&key.equals(t);}
   void notice(String text){denials++;}
   long voiceRequest(long at){return at;}
   void start(Replay context,long at){starts++;}
 }
 class Companion { CompanionSession session=new CompanionSession(); }
 Companion companion=new Companion();
 long stageAdmission;
 boolean resumed=true,chatFailed;
 int active=0,HOME=0;
 boolean hasWindowFocus(){return true;}
 boolean isFinishing(){return false;}
 void syncKeepworkTokenFromChat(Page p,String url,Runnable cb){cb.run();}
 //EXTRACT
 VoiceArbiter arb=VoiceArbiter.shared();
 void grant(){if(!arb.acquireWebCapture(webMicOwner,this::retireWebMicrophone))throw new AssertionError();//GRANT}
 void started(){String url=chat.url;//NAV}
 void commitOnly(){String url=chat.url;//COMMIT}
 void readyOnly(){String url=chat.url;//READY}
 void committed(){started();commitOnly();readyOnly();}
 void navigate(){
   committed();
   if(pendingChatDraftJson!=null){
     chat.answer("true");chat.tick();chat.answer("1");
   }
 }
 boolean waiting(){return webMicGranted&&retiringWebMic&&arb.webCaptureOutstanding();}
 boolean done(){return !webMicGranted&&!retiringWebMic&&!arb.webCaptureOutstanding();}
 boolean run(String test){
   grant();retireWebMicrophone();retireWebMicrophone();
   if(chat.queue.size()!=1||!waiting()||chat.reloads!=0)throw new AssertionError();
   switch(test){
   case "retryStable": case "retryAfterDrift":
      if(test.equals("retryAfterDrift"))chat.url+="#A";
      chat.answer(TEST);
      chat.tick();if(!chat.queue.isEmpty())chat.answer(TEST);
      startStageVoice(1);
      if(companion.session.starts!=0||companion.session.denials!=1||!waiting())return false;
      if(chat.reloads==1)navigate();
      startStageVoice(2);
      System.out.printf("launch %s starts=%d notices=%d%n",test,companion.session.starts,companion.session.denials);
      return done()&&companion.session.starts==1&&companion.session.denials==1;
   case "commit":chat.answer(TEST);if(!waiting()||chat.reloads!=1)return false;navigate();return done()&&chat.restore!=null&&chat.restore.contains(TEST);
   case "released":navigate();chat.answer(TEST);return done()&&chat.reloads==0&&chat.restore==null;
   case "identity":chat.answer(TEST);identity="b";navigate();return done()&&chat.restore==null;
   case "otherUrl":chat.answer(TEST);chat.url+="#b";navigate();return done()&&chat.restore==null;
   case "empty":chat.answer("\"\"");navigate();return done()&&chat.restore==null&&chat.reloads==1;
   case "destroy":dead=true;chat.answer(TEST);return chat.reloads==0;
   case "lateRegrant":navigate();grant();chat.answer(TEST);return chat.reloads==0&&pendingChatDraftJson==null&&webMicGranted;
   case "nextRetirement":navigate();grant();retireWebMicrophone();chat.answer(TEST);chat.answer("\"new\"");navigate();return done()&&chat.reloads==1&&chat.restore!=null&&!chat.restore.contains(TEST)&&chat.restore.contains("\"new\"");
   case "pendingNavigation":document++;chat.answer(TEST);return waiting()&&chat.reloads==0&&pendingChatDraftJson==null;
   case "driftIdentity":identity="b";chat.url+="#b";chat.answer(TEST);if(!chat.queue.isEmpty())chat.answer(TEST);if(chat.reloads!=1||!waiting())return false;navigate();return done()&&chat.restore==null;
   case "churn":
   case "hash":
   case "query":
   case "jsRace":
     int changes=test.equals("churn")?2:1;
     for(int i=0;i<changes;i++){
       if(!test.equals("jsRace"))chat.url=ROOT+(test.equals("query")?"?v=":"#")+i;
       chat.answer(test.equals("jsRace")?"false":"\"old\"");
       if(!waiting()||chat.reloads!=0||pendingChatDraftJson!=null)return false;
       chat.tick();
       if(chat.queue.size()!=1)return false;
     }
     chat.answer(TEST);
     if(!waiting()||chat.reloads!=1||!chat.delayed.isEmpty())return false;
     navigate();
     return done()&&chat.restore!=null&&chat.restore.contains(TEST)&&!chat.restore.contains("\"old\"");
   case "logout":chat.answer(TEST);identity="";navigate();return done()&&chat.restore==null;
   case "logoutBeforeReply":
     identity="";chat.answer(TEST);identity="a";
     if(chat.reloads!=1)return false;
     navigate();return done()&&chat.restore==null;
   case "crossOrigin":
     chat.answer(TEST);chat.url="https://other.invalid/";started();chat.url=ROOT;navigate();
     return done()&&chat.restore==null;
   case "delayedNewDocument":
     chat.answer("true");
     if(chat.delayed.size()!=1)return false;
     navigate();grant();retireWebMicrophone();chat.tick();
     return waiting()&&chat.queue.size()==1&&chat.reloads==0;
   case "watchdog":
     root.pending.run();
     chat.answer(TEST);
     if(!waiting()||chat.reloads!=1||pendingChatDraftJson!=null)return false;
     navigate();return done()&&chat.restore==null;
   case "samePageRegrant":
     releaseWebMicrophone();grant();retireWebMicrophone();
     chat.answer(TEST);return waiting()&&chat.reloads==0&&pendingChatDraftJson==null;
   case "workspace":
     chat.answer(TEST);companion.session.key="other";navigate();
     return done()&&chat.restore==null;
   case "settled":
   case "limit":
     for(int i=0;i<3;i++){
       if(chat.queue.size()!=1)return false;
       chat.url=ROOT+"#"+i;chat.answer(TEST);
     }
     if(chat.reloads!=0||chat.delayed.size()!=1||pendingChatDraftJson!=null)return false;
     chat.tick();
     if(test.equals("limit"))chat.url=ROOT+"#3";
     chat.answer("\"fresh\"");
     if(test.equals("settled")){
       if(chat.reloads!=1||!waiting())return false;
       navigate();return done()&&chat.restore!=null&&chat.restore.contains("\"fresh\"")&&!chat.restore.contains(TEST);
     }
     return chat.reloads==1&&waiting()&&pendingChatDraftJson==null&&chat.queue.isEmpty()&&chat.delayed.isEmpty();
   case "timeout":
     for(int i=0;i<9;i++){
       if(chat.queue.size()!=1)return false;
       chat.answer("true");chat.tick();
     }
     return waiting()&&chat.reloads==1&&chat.queue.isEmpty()&&pendingChatDraftJson==null;
   case "readyFirst":case "commitFirst":case "readyThenNavigate":case "commitThenNavigate":
     chat.answer(TEST);started();
     boolean readyFirst=test.startsWith("ready");
     if(readyFirst){readyOnly();readyOnly();}else{commitOnly();commitOnly();}
     if(!chat.queue.isEmpty()||chat.restore!=null||pendingChatDraftJson==null||waiting()!=readyFirst)return false;
     if(test.endsWith("Navigate"))started();
     if(readyFirst)commitOnly();else readyOnly();
     commitOnly();readyOnly();
     if(!done())return false;
     if(test.endsWith("Navigate"))return chat.queue.isEmpty()&&pendingChatDraftJson==null&&chat.restore==null;
     if(chat.queue.size()!=1)return false;
     chat.answer("true");chat.tick();chat.answer("1");
     return chat.restore!=null&&chat.restore.contains(TEST)&&chat.queue.isEmpty()&&pendingChatDraftJson==null;
   case "restoreABA":case "restoreDocument":case "restoreAccount":case "restoreAddress":
   case "restoreTimeout":case "restoreLost":case "restoreRegrant":case "restoreStable":
     chat.answer(TEST);committed();
     if(chat.queue.size()!=1||chat.read.contains(TEST)||chat.restore!=null)return false;
     chat.answer("true");chat.tick();
     if(test.equals("restoreABA")){
       companion.session.key="b";companion.session.selection++;
       companion.session.key="a";companion.session.selection++;
     }
     if(test.equals("restoreDocument"))started();
     if(test.equals("restoreAccount"))identity="b";
     if(test.equals("restoreAddress"))chat.url+="#changed";
     if(test.equals("restoreLost"))root.pending.run();
     if(test.equals("restoreRegrant"))grant();
     if(test.equals("restoreTimeout")){
       for(int i=0;i<8;i++){chat.answer("true");chat.tick();}
     }else chat.answer("1");
     if(test.equals("restoreStable"))return chat.restore!=null&&chat.restore.contains(TEST);
     return chat.restore==null&&pendingChatDraftJson==null&&root.pending==null;
   case "jsChecks":
     System.out.println("READ "+chat.read);
     chat.answer(TEST);committed();
     System.out.println("PROBE "+chat.read);
     chat.answer("true");chat.tick();
     System.out.println("POLL "+chat.read);
     chat.answer("1");
     System.out.println("WRITE "+chat.restore);return chat.restore!=null;
   default:throw new AssertionError();
   }
 }
 public static void main(String[] args){
   int fail=0;
   for(String name:("commit released identity otherUrl empty destroy lateRegrant nextRetirement pendingNavigation "
     +"driftIdentity hash query churn retryStable retryAfterDrift logout logoutBeforeReply crossOrigin "
     +"delayedNewDocument jsRace watchdog samePageRegrant workspace settled limit timeout readyFirst commitFirst readyThenNavigate commitThenNavigate restoreABA restoreStable restoreDocument restoreAccount restoreAddress restoreTimeout restoreLost restoreRegrant jsChecks").split(" ")){
     Replay r=new Replay();boolean ok=r.run(name);if(!ok)fail++;
     System.out.println((ok?"PASS ":"FAIL ")+name);
     r.releaseWebMicrophone();
   }
   System.out.println("failed="+fail);if(fail!=0)System.exit(1);
 }
}
'''
harness = harness.replace('//COMMIT',commit+'\n').replace('//READY',ready+'\n')
harness = harness.replace('//EXTRACT',methods).replace('//GRANT',grant+'\n').replace('//NAV',navigate+'\n')
with tempfile.TemporaryDirectory() as out:
    source = Path(out)/'Replay.java'
    source.write_text(harness)
    subprocess.run([jdk/'javac','-encoding','UTF-8','-d',out,java/'VoiceArbiter.java',java/'ConversationTimeline.java',source],check=True)
    result = subprocess.run([jdk/'java','-cp',out,'com.keepwork.mobile.Replay'],text=True,stdout=subprocess.PIPE)
    code = {}
    for line in result.stdout.splitlines():
        if line.startswith(('READ ','WRITE ','POLL ','PROBE ')):
            key,body=line.split(' ',1)
            code[key]=body
        else:
            print(line,flush=True)
    # Exercise the generated JS with synthetic local storage and editor, never a real page.
    checks = r"""
const assert = require('node:assert/strict');
const {webcrypto} = require('node:crypto');
const url = "https://local.invalid/chat";
const location = {href:url,origin:"https://local.invalid"};
let login="a", events=0, reads=0, change, stall=false;
const localStorage = {getItem:k=>login};
let pendingDigest;
const crypto = {subtle:{digest:(...args)=>pendingDigest=runDigest(...args)}};
async function runDigest(...args){
    if(stall){stall=false;return new Promise(()=>{});}
    const digest=await webcrypto.subtle.digest(...args);
    if (change) change();
    return digest;
}
let text="value";
const input={get value(){reads++;return text},set value(v){text=v},innerText:"",
    dispatchEvent:e=>{assert.equal(e.type,"input");events++}};
const document={getElementById:id=>id==="chatInput"?input:null};
const setTimeout = (fn,ms)=>global.setTimeout(fn,ms).unref();
const read=()=>READ_SCRIPT;
const probe=()=>PROBE_SCRIPT;
const poll=()=>POLL_SCRIPT;
const apply=()=>WRITE_SCRIPT;
async function restore(beforeApply){
    assert.equal(probe(),true);
    await settle();
    const status=poll();
    assert.ok(status===1||status===false||status===null, "unexpected restore status");
    if(status!==1)return;
    if(beforeApply)beforeApply();
    apply();
}
async function settle(){
    // Wait for this digest, not elapsed time or extra polls (poll four retries).
    const current=pendingDigest;
    pendingDigest=undefined;
    assert.ok(current, "missing digest");
    let timer;
    try {
        await Promise.race([current, new Promise((_,reject)=>{
            timer=global.setTimeout(()=>reject(new Error("digest timeout")),2000);
        })]);
        await new Promise(resolve=>setImmediate(resolve)); // drain the page's promise chain
    } finally {
        clearTimeout(timer);
    }
}
async function sample(){
    const status=read();
    if(status!==true)return status;
    await settle();
    const key=Object.keys(document).find(k=>k.startsWith("__draft_"));
    return document[key]();
}
(async()=>{
    assert.equal(await sample(),"value");
    stall=true;assert.equal(read(),true);
    const key=Object.keys(document).find(k=>k.startsWith("__draft_"));
    const stalled=pendingDigest;
    for(let i=0;i<3;i++)assert.equal(document[key](),true);
    assert.equal(pendingDigest,stalled);
    assert.equal(document[key](),true);
    assert.notEqual(pendingDigest,stalled);
    await settle();assert.equal(document[key](),"value");
    location.href+="#changed";reads=0;assert.equal(await sample(),false);assert.equal(reads,0);
    location.href=url;login="b";assert.equal(await sample(),null);assert.equal(reads,0);
    login="a";change=()=>login="b";assert.equal(await sample(),null);assert.equal(reads,0);
    login="a";change=()=>location.href=url+"#B";assert.equal(await sample(),false);assert.equal(reads,0);
    location.href=url;change=null;await restore();assert.equal(text,"value");
    text="";
    for(const next of [null,"b"]){
        login=next;await restore();assert.equal(text,"");
    }
    login="a";change=()=>login="b";await restore();assert.equal(text,"");
    login="a";change=()=>location.href=url+"#B";await restore();assert.equal(text,"");
    location.href=url;change=()=>text="new";await restore();assert.equal(text,"new");
    text="";change=null;
    await restore(()=>login="b");assert.equal(text,"");login="a";
    await restore(()=>location.href=url+"#x");assert.equal(text,"");location.href=url;
    await restore(()=>text="new");assert.equal(text,"new");text="";
    await restore();assert.equal(text,"draft 🌿");text="";
    apply();assert.equal(text,"");assert.equal(events,1);
    events=0;await restore();await restore();
    assert.equal(text,"draft 🌿");assert.equal(events,1);
    text="";events=0;input.innerText="default";
    assert.equal(await sample(),"");
    for(const flag of ["readOnly","disabled"]){
        await restore(()=>input[flag]=true);
        assert.equal(text,"");assert.equal(events,0);
        input[flag]=false;
    }
    await restore();assert.equal(text,"draft 🌿");assert.equal(events,1);
    delete input.value;input.innerText="";events=0;
    await restore();assert.equal(input.innerText,"");assert.equal(events,0);
    input.isContentEditable=true;
    await restore();assert.equal(input.innerText,"draft 🌿");assert.equal(events,1);
    assert.equal(await sample(),"draft 🌿");
    console.log("PASS JS cleared textarea, readonly, disabled, plain and editable elements");
    console.log("PASS JS signed swap/read/write, logout, in-flight identity/URL/editor change, single input");
})().catch(e=>{console.error(e);process.exitCode=1});
"""
    js = subprocess.run(['node','-e',checks.replace('READ_SCRIPT',code['READ']).replace('WRITE_SCRIPT',code['WRITE']).replace('PROBE_SCRIPT',code['PROBE']).replace('POLL_SCRIPT',code['POLL'])])
    raise SystemExit(result.returncode or js.returncode)
