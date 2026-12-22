package com.keepwork.mobile;
import java.io.*;
import java.net.*;
import java.util.*;
import org.json.*;
import java.nio.charset.StandardCharsets;
import android.os.SystemClock;
final class LocalVision extends HttpURLConnection{
 private final ByteArrayOutputStream data=new ByteArrayOutputStream();
 private byte[] answer;
 private volatile boolean cancelled;
 private static String profile;
 private static volatile boolean warm;
 private static int visionMs;
 static void profile(String name,int budget)throws IOException{
  if(profile!=null||budget<50||budget>6000||!name.matches("[a-z_]+"))throw new IOException();
  profile=name;
  visionMs=budget;
  Lab.log("NETWORK profile="+name+" cold_ms="+coldMs()+" vision_ms="+visionMs);
 }
 private static long coldMs(){return "normal".equals(profile)?1200:0;}
 private void connectSimulated()throws IOException{
  if(profile==null||cancelled)throw new IOException();
  boolean reuse=warm;
  long waitMs=reuse?0:coldMs();
  Lab.log("TRANSPORT "+getRequestMethod()+" reused="+reuse+" delay_ms="+waitMs);
  if(waitMs>0)SystemClock.sleep(waitMs);
  if(cancelled)throw new IOException();
  warm=true;
 }
 private int preflight()throws IOException{
  boolean safe=!getDoOutput()&&data.size()==0&&!getInstanceFollowRedirects()
   &&"null".equals(getRequestProperty("Origin"))&&"POST".equals(getRequestProperty("Access-Control-Request-Method"))
   &&"authorization,content-type".equals(getRequestProperty("Access-Control-Request-Headers"));
  for(String header:getRequestProperties().keySet()){
   if(!Arrays.asList("content-type","cache-control","origin","access-control-request-method","access-control-request-headers","accept").contains(header.toLowerCase(Locale.ROOT)))safe=false;
   for(String v:getRequestProperties().get(header))if(v.contains(Lab.DEMO)||v.contains("Bearer ")||v.contains("data:image"))safe=false;
  }
  if(!safe){Lab.log("ERROR_UNSAFE_OPTIONS");throw new IOException();}
  Lab.log("PREFLIGHT anonymous=true body_bytes=0 cors=true redirects=false");
  connectSimulated();
  Lab.log("PREFLIGHT_DONE status=204");
  answer=new byte[0];return 204;
 }
 LocalVision(URL target){super(target);}
 public void connect(){}
 public boolean usingProxy(){return false;}
 public void disconnect(){cancelled=true;data.reset();}
 public OutputStream getOutputStream()throws IOException{
  if("OPTIONS".equals(getRequestMethod())){Lab.log("ERROR_PREFLIGHT_OUTPUT");throw new IOException();}
  if(cancelled||!("Bearer "+Lab.DEMO).equals(getRequestProperty("Authorization"))||!"POST".equals(getRequestMethod()))throw new IOException();
  Lab.log("POST_START");connectSimulated();
  Lab.log("REQUEST_OUT");return data;
 }
 public int getResponseCode()throws IOException{
  if(cancelled)throw new IOException();
  if("OPTIONS".equals(getRequestMethod()))return preflight();
  try{
   JSONObject request=new JSONObject(data.toString("UTF-8"));data.reset();
   JSONArray m=request.getJSONArray("messages");
   JSONArray content=m.getJSONObject(m.length()-1).getJSONArray("content");
   String uri=content.getJSONObject(1).getJSONObject("image_url").getString("url");
   if(!uri.startsWith("data:image/jpeg;base64,"))throw new IOException();
   byte[] jpg=Base64.getDecoder().decode(uri.substring(uri.indexOf(',')+1));
   String kind=CardRead.read(jpg,()->!cancelled);int len=jpg.length;Arrays.fill(jpg,(byte)0);
   if(kind.isEmpty()){Lab.log("BAD_CARD");throw new IOException();}
   Lab.log("IMAGE "+kind+" bytes="+len+" max_tokens="+request.optInt("max_tokens"));
   long until=SystemClock.elapsedRealtime()+visionMs;
   while(!cancelled&&SystemClock.elapsedRealtime()<until)SystemClock.sleep(Math.min(30,Math.max(1,until-SystemClock.elapsedRealtime())));
   if(cancelled)throw new InterruptedIOException();
   JSONObject result=new JSONObject().put("choices",new JSONArray().put(new JSONObject().put("finish_reason","stop").put("message",new JSONObject().put("content",kind))));
   answer=result.toString().getBytes(StandardCharsets.UTF_8);
   Lab.log("IMAGE_COMPLETE "+kind);return 200;
  }catch(Exception e){Lab.log(cancelled?"IMAGE_CANCELLED":"IMAGE_ERROR "+e.getClass().getSimpleName());throw new IOException();}
 }
 public String getContentType(){return "application/json";}
 public long getContentLengthLong(){return answer==null?-1:answer.length;}
 public InputStream getInputStream(){return new ByteArrayInputStream(answer);}
}
