package com.keepwork.mobile;

import android.content.Context;
import android.net.Uri;
import android.webkit.WebMessage;
import android.webkit.WebMessagePort;
import android.webkit.WebView;
import org.json.JSONObject;
import java.io.*;
import java.nio.charset.StandardCharsets;
import java.util.UUID;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

final class ChatWorkspaceBridge {
    private static final Uri ORIGIN = Uri.parse(BuildConfig.CHAT_ORIGIN);
    private final WebView view;
    private final WorkingPet pet;
    private final Runnable interaction;
    private final File root;
    private final String script, surface, surfaceFilter;
    private final ExecutorService worker=Executors.newSingleThreadExecutor();
    private WebMessagePort port;
    private int generation;

    ChatWorkspaceBridge(Context context, WebView view, WorkingPet pet, Runnable interaction) {
        this.interaction=interaction;
        this.pet=pet;this.view=view; root=new File(context.getFilesDir(),"workspace");
        script=asset(context,"mobileMcpBridge.js");
        surface=asset(context,"mobileChatSurface.js");
        surfaceFilter=asset(context,"chatSurfaceFilter.js");
    }
    private static String asset(Context context,String name){
        try(InputStream in=context.getAssets().open(name); ByteArrayOutputStream out=new ByteArrayOutputStream()) {
            byte[] buf=new byte[8192];for(int n;(n=in.read(buf))!=-1;)out.write(buf,0,n);
            return out.toString("UTF-8");
        } catch(IOException e){throw new IllegalStateException(e);}
    }
    private static String normalizedPath(String raw) {
        if (raw == null || raw.isEmpty()) return "/";
        return raw.length() > 1 && raw.endsWith("/") ? raw.substring(0, raw.length() - 1) : raw;
    }
    private static boolean trusted(String raw) {
        if(raw==null || !SceneCache.chatAllowed(raw)) return false;
        Uri url=Uri.parse(raw);
        return "https".equals(url.getScheme()) && BuildConfig.CHAT_AUTHORITY.equals(url.getEncodedAuthority())
                && normalizedPath(BuildConfig.CHAT_PATH).equals(normalizedPath(url.getEncodedPath()));
    }
    void reset() {
        generation++;
        if(port!=null){port.close();port=null;}
    }
    void attach(String url, Runnable display, Runnable failed) {
        if(!trusted(url)||!trusted(view.getUrl())) {reset();display.run();return;}
        reset(); int epoch=generation;
        String nonce=UUID.randomUUID().toString();
        String expectedPath = normalizedPath(BuildConfig.CHAT_PATH);
        String expectedPathNoSlash = "/".equals(expectedPath) ? "" : expectedPath;
        String bridgeCfg = "window.__BAIFAN_MOBILE_BRIDGE__={"
            + "origin:" + JSONObject.quote(BuildConfig.CHAT_ORIGIN) + ","
            + "pathname:" + JSONObject.quote(expectedPathNoSlash) + ","
            + "mcpPort:" + BuildConfig.MCP_PORT + ","
            + "serviceName:" + JSONObject.quote(BuildConfig.MCP_SERVICE_NAME) + ","
            + "runtimeProduct:" + JSONObject.quote(BuildConfig.MCP_RUNTIME_PRODUCT) + ","
            + "displayName:" + JSONObject.quote(BuildConfig.BRAND_DISPLAY_NAME) + ","
            + "displayNameEn:" + JSONObject.quote(BuildConfig.BRAND_DISPLAY_NAME_EN) + ","
            + "hideOriginInUi:" + BuildConfig.HIDE_ORIGIN_IN_UI
            + "};";
        String bootstrap="(()=>{if(top!==self||location.origin!=="+JSONObject.quote(BuildConfig.CHAT_ORIGIN)
            +"||location.pathname.replace(/\\/$/,'')!=="+JSONObject.quote(expectedPathNoSlash)+")return;"
            +bridgeCfg
            +surface+"\n"
            +surfaceFilter+"\n"
            +"let pending=new Map(),n=0,port;const receive=e=>{if(e.data!=='"+nonce+"'||!e.ports[0])return;"
            +"removeEventListener('message',receive);port=e.ports[0];port.onmessage=ev=>{const v=JSON.parse(ev.data),entry=pending.get(v.seq);"
            +"if(entry){pending.delete(v.seq);entry(v.response)}};"
            +"window.keepworkMobileRpcRequest=json=>new Promise((ok,fail)=>{if(typeof json!=='string'||json.length>1048576)return fail(Error('Invalid request'));"
            +"const seq=++n;pending.set(seq,ok);port.postMessage(JSON.stringify({seq,request:json}));});"
            +"const notify=()=>{const box=document.getElementById('chatInput');const text=(box?.value||box?.innerText||'').trim().slice(0,2048);if(text)port.postMessage(JSON.stringify({petTask:text}));};"
            +"const click=e=>{if(e.isTrusted&&e.target.closest?.('#chatSendBtn'))notify()};"
            +"const key=e=>{if(e.isTrusted&&e.target.closest?.('#chatInput')&&e.key==='Enter'&&!e.isComposing&&!e.shiftKey&&!e.altKey)notify()};"
            +"const input=e=>{if(e.isTrusted)port.postMessage(JSON.stringify({userInput:true}))};"
            +"window.__kwPetDetach?.();document.addEventListener('input',input,true);document.addEventListener('click',click,true);document.addEventListener('keydown',key,true);"
            +"window.__kwPetDetach=()=>{document.removeEventListener('input',input,true);document.removeEventListener('click',click,true);document.removeEventListener('keydown',key,true)};"
            +script+"\n};addEventListener('message',receive);return true;})()";
        view.evaluateJavascript(bootstrap, ready->{
            if(epoch!=generation||!trusted(view.getUrl()))return;
            if(!"true".equals(ready)){failed.run();return;}
            display.run();
            WebMessagePort[] channel=view.createWebMessageChannel();
            port=channel[0];
            port.setWebMessageCallback(new WebMessagePort.WebMessageCallback(){
                @Override public void onMessage(WebMessagePort sender,WebMessage msg){
                    if(sender!=port||epoch!=generation||!trusted(view.getUrl()))return;
                    String payload=msg.getData();if(payload==null||payload.length()>7*1024*1024)return;
                    final int seq;final String request;
                    try{JSONObject data=new JSONObject(payload);
                        if(data.optBoolean("userInput")){interaction.run();return;}
                        if(data.has("petTask")){String task=data.optString("petTask");if(pet!=null&&task.length()<=2048)pet.task(task);return;}
                        seq=data.getInt("seq");request=data.getString("request");}catch(Exception e){return;}
                    worker.execute(()->{
                        String response;
                        try{
                            if(!root.isDirectory()&&!root.mkdirs())throw new IOException();
                            byte[] result=WorkspacePane.rpc(root.getAbsolutePath(),request.getBytes(StandardCharsets.UTF_8));
                            if(result==null)throw new IOException();
                            response=new String(result,StandardCharsets.UTF_8);
                        }catch(Exception e){response="{\"jsonrpc\":\"2.0\",\"id\":null,\"error\":{\"code\":-32603,\"message\":\"Workspace unavailable\"}}";}
                        final String answer=response;
                        view.post(()->{
                            if(sender!=port||epoch!=generation||!trusted(view.getUrl()))return;
                            try {
                                JSONObject rpc=new JSONObject(request),result=new JSONObject(answer).optJSONObject("result");
                                if(pet!=null&&"tools/call".equals(rpc.optString("method"))&&result!=null&&!result.optBoolean("isError"))
                                    pet.chatTool(rpc.getJSONObject("params").optString("name"));
                            } catch(Exception ignored) { }
                            try{sender.postMessage(new WebMessage(new JSONObject().put("seq",seq).put("response",answer).toString()));}catch(Exception ignored){}
                        });
                    });
                }
            });
            view.postWebMessage(new WebMessage(nonce,new WebMessagePort[]{channel[1]}),ORIGIN);
        });
    }
    void close(){reset();worker.shutdown();}
}
