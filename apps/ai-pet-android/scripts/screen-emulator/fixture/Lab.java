package com.keepwork.mobile;
import android.app.*;
import android.os.*;
import android.content.*;
import android.provider.Settings;
import java.lang.reflect.Field;
public class Lab extends Activity {
 static final String DEMO="SyntheticOfflineOnly";
 static void log(String text){android.util.Log.i("BaifanTest",text+" t="+SystemClock.elapsedRealtime());}
 static boolean isolated(Context c){return "com.baifan.mobile.offlineqa".equals(c.getPackageName())&&Build.VERSION.SDK_INT==35&&(Build.HARDWARE.contains("ranchu")||Build.HARDWARE.contains("goldfish"))&&Settings.Global.getInt(c.getContentResolver(),Settings.Global.AIRPLANE_MODE_ON,0)==1;}
 public void onCreate(Bundle b) {
  super.onCreate(b);if(!isolated(this)){finish();return;}
  String mode=getIntent().getStringExtra("mode");
  boolean overlay="overlay".equals(getIntent().getStringExtra("profile"));
  if(overlay&&"share".equals(mode)&&PetOverlayService.isRunning()){
   PhoneScreenActivity.launch(this,CompanionSession.get(this));
  }
  if("setup".equals(mode))new Thread(()->{
   try {
    LocalVision.profile(getIntent().getStringExtra("profile"),getIntent().getIntExtra("visionMs",450));
    new RelayStore(this).saveKeepworkToken(DEMO);
    getSharedPreferences("working-pet",0).edit().putBoolean("v5-enabled",true).putString("role","gpt").commit();
    String t=PersonalVoice.redeem(this,"127.0.0.1","00000000");
    String scope=CompanionSession.VoiceLogin.read(this).authenticatedScope();
    if(scope.isEmpty()||t.isEmpty())throw new java.io.IOException();
    PersonalVoice.remember(this,"127.0.0.1",t,scope);
    runOnUiThread(()->{
     CompanionSession s=CompanionSession.get(this);s.refresh();
     DragonVoice.Profile p=DragonVoice.forRole(this,s.target.role);
     log("INIT build="+BuildConfig.VERSION_CODE+" login="+s.signedIn()+" personal="+(p!=null&&PersonalVoice.isPersonal(p.voice))+" paired="+PersonalVoice.paired(this,s.target.scope));
     if(overlay){
      // Wait for the driver to measure the actual windows before requesting projection.
      s.prefs.edit().putBoolean("pinned",true).apply();
      if(!PetOverlayService.start(this,s.target.role,false))log("ERROR_OVERLAY_PERMISSION");
     }else PhoneScreenActivity.launch(this,s);
    });
   }catch(Throwable e){log("ERROR_PAIR "+e.getClass().getSimpleName()+" L"+e.getStackTrace()[0].getLineNumber());}
  }).start();
  if("voice".equals(mode))getWindow().getDecorView().postDelayed(()->{
   CompanionSession s=CompanionSession.current();
   if(s==null||!s.signedIn()||PhoneScreenService.active()==null){log("MISSING_GRANT");return;}
   VoiceSessionService.addListener(new VoiceSessionService.StateListener(){
    public void onVoiceState(String state,boolean active,boolean muted,boolean paused,String status,String user,String ai,float level){}
    @Override public void onSubtitle(String target,String item,boolean user,boolean definite,String text){
     log("SUBTITLE "+(user?"user":"assistant")+" "+(definite?"final":"partial")+" chars="+text.length());
    }
   });
   s.start(this,s.voiceRequest(SystemClock.elapsedRealtime()));log("VOICE_DISPATCH");new Watch().run();
  },320);
 }
 static Object read(Class<?> cls,Object target,String name)throws Exception{
  Field f=cls.getDeclaredField(name);f.setAccessible(true);return f.get(target);
 }
 static class Watch implements Runnable {
  long previous;int lastHead;String last="";PhoneScreenFrames frames;int loops;
  final Handler ui=new Handler(Looper.getMainLooper());
  public void run(){
   try{
    VoiceSessionService svc=(VoiceSessionService)read(VoiceSessionService.class,null,"instance");
    if(svc!=null){
     VoiceAudio<?,?> audio=(VoiceAudio<?,?>)read(VoiceSessionService.class,svc,"audio");
     VoiceAudio.Device<?> owner=audio.player();
     android.media.AudioTrack track=owner==null?null:(android.media.AudioTrack)owner.get();
     if(track!=null){
      int head=track.getPlaybackHeadPosition();
      if(head>lastHead)log("ADVANCE frames="+head);
      lastHead=head;
     }
    }
    PhoneScreenService s=PhoneScreenService.active();
    if(s!=null)frames=(PhoneScreenFrames)read(PhoneScreenService.class,s,"frames");
    if(frames!=null){
     long stamp=frames.expiresAt()-2500;
     if(stamp>0&&stamp!=previous){previous=stamp;log("FRAME "+stamp);}
    }
    String snapshot="voice="+VoiceSessionService.isRunning()+" share="+(s!=null)+" sampling="+(s!=null&&Boolean.TRUE.equals(read(PhoneScreenService.class,s,"sampling")))+" mute="+VoiceSessionService.isMuted()+" pause="+VoiceSessionService.isPaused()+" cached="+(frames!=null&&read(PhoneScreenFrames.class,frames,"latest")!=null);
    if(svc!=null)snapshot+=" ready="+read(VoiceSessionService.class,svc,"ready")+" captured="+read(VoiceSessionService.class,svc,"captured")+" personal="+read(VoiceSessionService.class,svc,"personalRouteActive")+" playing="+(read(VoiceSessionService.class,svc,"playbackStream")!=null||read(VoiceSessionService.class,svc,"draining")!=null);
    snapshot+=" visible="+(s!=null&&s.contentVisible())+" pending="+(s!=null&&read(PhoneScreenService.class,s,"pending")!=null);
    if(svc!=null)snapshot+=" generation="+read(VoiceSessionService.class,svc,"playbackGeneration")+" emitted="+read(VoiceSessionService.class,svc,"tracedStream");
    if(!snapshot.equals(last)){log("STATE "+snapshot);last=snapshot;}
    if(++loops<3600&&(loops<45||VoiceSessionService.isRunning()||s!=null))ui.postDelayed(this,60);
   }catch(Throwable e){log("WATCH_ERROR "+e.getClass().getSimpleName());}
  }
 }
 public static class Action extends BroadcastReceiver{
  public void onReceive(Context c,Intent i){
   if(!isolated(c))return;
   CompanionSession s=CompanionSession.current();if(s==null)return;
   String action=i.getStringExtra("mode");
   switch(action){
    case "mute":s.voiceAction(VoiceSessionService.ACTION_TOGGLE_MUTE);break;
    case "pause":s.voiceAction(VoiceSessionService.ACTION_PAUSE);break;
    case "resume":s.voiceAction(VoiceSessionService.ACTION_RESUME);break;
    case "stop":PhoneScreenService.stopSharing();break;
    case "hangup":s.hangup();break;
    default:return;
   }
   log("COMMAND "+action);
  }
 }
}
