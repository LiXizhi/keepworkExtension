import { wechatWindowSend } from './wechatWindowSend';

// Embedded so all three Node daemon packages ship the same Windows helper.
export const wechatWindowScript = String.raw`
param($request)
$ErrorActionPreference = 'Stop'
# Add-Type compiles a temporary assembly. A low-integrity helper cannot write
# the normal Temp directory, so keep that compilation under LocalLow.
$wxTemp = Join-Path $env:USERPROFILE 'AppData\LocalLow\keepwork-mcp'
if (!(Test-Path -LiteralPath $wxTemp)) { New-Item -ItemType Directory -Force -Path $wxTemp | Out-Null }
$env:TEMP = $wxTemp
$env:TMP = $wxTemp
# A daemon launched from pwsh can inherit the PowerShell 7 module search path.
Import-Module (Join-Path $PSHOME 'Modules/Microsoft.PowerShell.Security/Microsoft.PowerShell.Security.psd1') -ErrorAction Stop
Add-Type -AssemblyName System.Windows.Forms, UIAutomationClient, UIAutomationTypes
Add-Type -ReferencedAssemblies System.dll,System.Core.dll,Accessibility.dll,System.Drawing.dll,System.Windows.Forms.dll -TypeDefinition @'
using System;
using System.Drawing;
using System.Drawing.Imaging;
using System.Text;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Threading;
// A helper processes one request. Once interrupted, never continue this request
// even if the keyboard becomes quiet again during a slow UIA call.
public static class WxTyping {
  public static EventWaitHandle Signal;
  public static bool Deferred, ManualReview;
  public static bool Blocked() {
    if (Signal != null && !Deferred) {
      try { Deferred = Signal.WaitOne(0); }
      catch { Deferred = ManualReview = true; }
    }
    return Deferred;
  }
}
public static class WxWindow {
  [StructLayout(LayoutKind.Sequential)] struct LastInput { public uint size, time; }
  [DllImport("user32.dll")] static extern bool GetLastInputInfo(ref LastInput info);
  [DllImport("user32.dll", EntryPoint="SendMessageTimeoutW")] static extern IntPtr SendWheel(IntPtr hwnd,uint msg,IntPtr w,IntPtr l,uint flags,uint ms,out IntPtr result);
  public static uint InputTick() {
    LastInput info = new LastInput { size = 8 };
    if (!GetLastInputInfo(ref info)) throw new InvalidOperationException();
    return info.time;
  }
  // GetLastInputInfo includes every desktop mouse move. Only a background
  // directory scan (never locating a chat for read/send) can ignore input
  // outside WeChat. Latch an interruption through the restoration phase.
  static bool scanInterrupted;
  public static bool UserChanged(uint tick, IntPtr backgroundList) {
    if (scanInterrupted || InputTick() == tick) return scanInterrupted;
    Point cursor;
    IntPtr front=GetForegroundWindow();
    if (backgroundList != IntPtr.Zero && front != IntPtr.Zero && GetPhysicalCursorPos(out cursor)) {
      int pid=WindowProcess(backgroundList), active=WindowProcess(front), hovered=WindowProcess(WindowFromPhysicalPoint(cursor));
      if (pid!=0 && active!=0 && hovered!=0 && active!=pid && hovered!=pid) return false;
    }
    return scanInterrupted=true;
  }
  // Per-read state. No hooks or keyboard capture. GetLastInputInfo alone
  // cannot tell typing in another app from scrolling an inactive window.
  public sealed class TranscriptInput {
    readonly IntPtr target;
    Point cursor;
    uint tick;
    bool active, stopped;
    public bool VerifyPosition;
    public TranscriptInput(IntPtr hwnd) {
      target=hwnd;
      tick=InputTick();
      active=GetForegroundWindow()==target;
      stopped=target==IntPtr.Zero || !GetPhysicalCursorPos(out cursor);
    }
    public bool Changed() {
      if (stopped || !IsWindowVisible(target) || IsIconic(target)) return stopped=true;
      Point next;
      uint now=InputTick();
      IntPtr front=GetForegroundWindow();
      if (!GetPhysicalCursorPos(out next)) return stopped=true;
      bool moved=next.X!=cursor.X || next.Y!=cursor.Y;
      bool input=now!=tick;
      bool focused=front==target;
      // Don't treat a keyboard focus transition (e.g. switching apps) as
      // typing in the transcript. A new click/focus on WeChat takes over.
      if (focused && !active) return stopped=true;
      if (input || moved) {
        IntPtr hit=WindowFromPhysicalPoint(next);
        bool over=hit==target || (hit!=IntPtr.Zero && GetAncestor(hit,2)==target);
        if (over && (GetAsyncKeyState(1)<0 || GetAsyncKeyState(2)<0 || GetAsyncKeyState(4)<0))
          return stopped=true;
        if (input && !moved && focused) {
          Thread.Sleep(90);
          Point after;
          if (!GetPhysicalCursorPos(out after)) return stopped=true;
          focused=GetForegroundWindow()==target;
          if (focused && next.X==after.X && next.Y==after.Y) return stopped=true;
        }
        // If the cursor is parked above inactive WeChat, the user's input
        // may be a wheel gesture or typing elsewhere. Recheck before moving.
        if (input && over && !focused && !moved) VerifyPosition=true;
      }
      // Advance the baseline even for unrelated input. A later hover must
      // never revive an old keystroke or a mouse move in another application.
      tick=now;
      cursor=next;
      active=focused;
      return false;
    }
  }
  public static bool WheelList(IntPtr hwnd,int x,int y,int units) {
    IntPtr result;
    return SendWheel(hwnd,0x020a,new IntPtr((-units)<<16),new IntPtr((y<<16)|(x&0xffff)),2,600,out result)!=IntPtr.Zero;
  }
  [StructLayout(LayoutKind.Sequential)] struct Point { public int X, Y; }
  [StructLayout(LayoutKind.Sequential)] struct Rect { public int Left, Top, Right, Bottom; }
  [StructLayout(LayoutKind.Sequential)] struct KeyInput {
    public ushort vk, scan; public uint flags, time; public UIntPtr extra;
  }
  [StructLayout(LayoutKind.Sequential)] struct MouseInput {
    public int x, y; public uint data, flags, time; public UIntPtr extra;
  }
  [StructLayout(LayoutKind.Explicit)] struct InputData {
    [FieldOffset(0)] public KeyInput key;
    [FieldOffset(0)] public MouseInput mouse;
  }
  [StructLayout(LayoutKind.Sequential)] struct Input { public uint type; public InputData data; }
  [DllImport("user32.dll")] static extern uint SendInput(uint count, Input[] inputs, int size);
  [DllImport("user32.dll")] static extern short GetAsyncKeyState(int key);
  [DllImport("user32.dll")] static extern bool GetPhysicalCursorPos(out Point p);
  [DllImport("user32.dll")] static extern bool SetPhysicalCursorPos(int x,int y);
  static Input Key(ushort vk, bool up) {
    return new Input { type = 1, data = new InputData { key = new KeyInput { vk = vk, flags = up ? 2u : 0u } } };
  }
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr FindWindow(string cls, IntPtr title);
  public static int WindowProcess(IntPtr h) {
    int pid; GetWindowThreadProcessId(h, out pid); return pid;
  }
  // Explorer's classic notification toolbar exposes its items through MSAA,
  // even when UI Automation sees only a Pane and no NotifyItemIcon buttons.
  [DllImport("user32.dll", CharSet=CharSet.Unicode)]
  static extern IntPtr FindWindowEx(IntPtr parent,IntPtr after,string cls,string title);
  [DllImport("oleacc.dll")]
  static extern int AccessibleObjectFromWindow(IntPtr window,uint objectId,ref Guid iid,
    [MarshalAs(UnmanagedType.Interface)] out Accessibility.IAccessible accessible);
  [DllImport("user32.dll")] static extern int GetDlgCtrlID(IntPtr window);
  static IntPtr ShellChild(IntPtr parent,string cls,int shellPid) {
    if (parent == IntPtr.Zero) return IntPtr.Zero;
    var child = FindWindowEx(parent,IntPtr.Zero,cls,null);
    return child != IntPtr.Zero && WindowProcess(child) == shellPid ? child : IntPtr.Zero;
  }
  // 0: unavailable, 1: invoked WeChat, 2: expanded the overflow (rescan before invoking).
  public static int InvokeClassicWechat(IntPtr shell,int shellPid,bool allowExpand,string[] titles) {
    if (shell == IntPtr.Zero || WindowProcess(shell) != shellPid || ClassName(shell) != "Shell_TrayWnd") return 0;
    var tray = ShellChild(shell,"TrayNotifyWnd",shellPid);
    var pager = ShellChild(tray,"SysPager",shellPid);
    var overflow = FindWindow("NotifyIconOverflowWindow",IntPtr.Zero);
    if (overflow != IntPtr.Zero && WindowProcess(overflow) != shellPid) return 0;
    Accessibility.IAccessible match = null;
    IntPtr toolbar = IntPtr.Zero;
    bool inOverflow = false;
    int child = 0;
    string name = null;
    var iid = typeof(Accessibility.IAccessible).GUID;
    foreach (var parent in new [] {pager,overflow}) {
      var bar = ShellChild(parent,"ToolbarWindow32",shellPid);
      if (bar == IntPtr.Zero) continue;
      Accessibility.IAccessible items;
      if (AccessibleObjectFromWindow(bar,0xfffffffc,ref iid,out items) != 0 || items == null) return 0;
      int count = items.accChildCount;
      for (int i=1; i<=count; ++i) {
        string label = (items.get_accName(i) ?? "").Trim();
        if (label != "微信" && label != "WeChat" && label != "Weixin") continue;
        if (match != null) return 0;
        match = items; toolbar = bar; child = i; name = label;
        inOverflow = parent == overflow;
      }
    }
    // A localized Qt main window can coexist with a hidden "Weixin" helper.
    // Only the unique tray label can disambiguate their distinct titles.
    if (titles.Length > 1 && Array.IndexOf(titles,name) < 0) return 0;
    // Toolbar positions can change between enumeration and the default action.
    if (match == null || WindowProcess(toolbar) != shellPid ||
        (int)match.get_accRole(child) != 0x2b || ((int)match.get_accState(child) & 1) != 0 ||
        (match.get_accName(child) ?? "").Trim() != name) return 0;
    if (inOverflow && !IsWindowVisible(overflow)) {
      // Win10 exposes the chevron as a plain Button (1502), sometimes only a Pane in UIA.
      // Use its own default action. Never invoke a hidden icon or reuse its old index.
      if (!allowExpand) return 0;
      var button = ShellChild(tray,"Button",shellPid);
      Accessibility.IAccessible chevron;
      if (button == IntPtr.Zero || GetDlgCtrlID(button) != 1502 || !IsWindowVisible(button) ||
          AccessibleObjectFromWindow(button,0xfffffffc,ref iid,out chevron) != 0 || chevron == null ||
          (int)chevron.get_accRole(0) != 0x2b || ((int)chevron.get_accState(0) & 0x18001) != 0 ||
          WindowProcess(button) != shellPid || IsWindowVisible(overflow)) return 0;
      chevron.accDoDefaultAction(0);
      return 2;
    }
    if (!IsWindowVisible(toolbar) || ((int)match.get_accState(child) & 0x18001) != 0 ||
        (match.get_accName(child) ?? "").Trim() != name) return 0;
    match.accDoDefaultAction(child);
    return 1;
  }
  delegate bool EnumProc(IntPtr h, IntPtr data);
  [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc callback, IntPtr data);
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out int pid);
  [DllImport("user32.dll")] static extern IntPtr GetWindow(IntPtr h, int cmd);
  [DllImport("user32.dll")] static extern IntPtr GetAncestor(IntPtr h, int flags);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern int GetClassName(IntPtr h, StringBuilder s, int max);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int cmd);
  [DllImport("user32.dll")] public static extern bool ShowWindowAsync(IntPtr h, int cmd);
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] static extern bool AttachThreadInput(uint caller, uint target, bool attach);
  [DllImport("kernel32.dll")] static extern uint GetCurrentThreadId();
  [DllImport("user32.dll")] static extern bool BringWindowToTop(IntPtr h);
  public static void ActivateWindow(IntPtr h, IntPtr foreground) {
    if (GetForegroundWindow() != foreground || WxTyping.Blocked() || SetForegroundWindow(h) || GetForegroundWindow() == h) return;
    int ignored;
    uint foregroundThread = GetWindowThreadProcessId(foreground, out ignored);
    uint current = GetCurrentThreadId();
    if (foregroundThread == 0 || foregroundThread == current ||
        !AttachThreadInput(current, foregroundThread, true)) return;
    try {
      if (GetForegroundWindow() != foreground || WxTyping.Blocked()) return;
      BringWindowToTop(h);
      if (!WxTyping.Blocked()) SetForegroundWindow(h);
    } finally {
      AttachThreadInput(current, foregroundThread, false);
    }
  }
  [DllImport("user32.dll")] static extern IntPtr WindowFromPhysicalPoint(Point p);
  [DllImport("user32.dll")] static extern IntPtr GetWindowDpiAwarenessContext(IntPtr h);
  [DllImport("user32.dll")] static extern IntPtr SetThreadDpiAwarenessContext(IntPtr context);
  [DllImport("user32.dll")] static extern bool PhysicalToLogicalPointForPerMonitorDPI(IntPtr h, ref Point p);
  [DllImport("user32.dll")] static extern bool PhysicalToLogicalPoint(IntPtr h, ref Point p);
  [DllImport("user32.dll")] static extern bool ScreenToClient(IntPtr h, ref Point p);
  [DllImport("user32.dll")] static extern bool GetClientRect(IntPtr h, out Rect r);
  [DllImport("user32.dll")] static extern bool PrintWindow(IntPtr h, IntPtr dc, uint flags);
  // Weixin's custom-drawn Qt window sometimes exposes no session controls.
  // Print only the selected HWND, never the desktop. Normalize to 96 DPI and
  // require the navigation rail, search box, divider and avatar column before OCR.
  public static Bitmap PreviewStrip(IntPtr h, int pid) {
    return PreviewStrip(h,pid,null);
  }
  public static Bitmap PreviewStrip(IntPtr h, int pid,string[] anchors) {
    if (!OwnsMainHandle(h,pid) || !IsWindowVisible(h) || IsIconic(h)) return null;
    var previous=SetThreadDpiAwarenessContext(GetWindowDpiAwarenessContext(h));
    try {
      double scale=GetDpiForWindow(h)/96.0;
      Rect r;
      if (scale<1 || scale>3 || !GetClientRect(h,out r) || r.Right<500*scale || r.Bottom<210*scale) return null;
      int width=Math.Min(480,(int)(r.Right/scale)), height=Math.Min(405,(int)(r.Bottom/scale));
      using (var raw=new Bitmap((int)(width*scale),(int)(height*scale),PixelFormat.Format32bppRgb)) {
        using (var g=Graphics.FromImage(raw)) {
          var dc=g.GetHdc();
          try { if (!PrintWindow(h,dc,3)) return null; } // client only, full content
          finally { g.ReleaseHdc(dc); }
        }
        if (!OwnsMainHandle(h,pid) || !IsWindowVisible(h) || IsIconic(h)) return null;
        using (var strip=new Bitmap(raw,width,height)) {
          var crop=CropSessions(strip);
          if(crop!=null && anchors!=null) {
            for(int i=0;i<Math.Min(anchors.Length,(height-80)/65);i++) anchors[i]=Avatar(strip,i);
          }
          return crop;
        }
      }
    } finally { if (previous!=IntPtr.Zero) SetThreadDpiAwarenessContext(previous); }
  }
  static bool Similar(Color a, Color b) {
    return Math.Abs(a.R-b.R)+Math.Abs(a.G-b.G)+Math.Abs(a.B-b.B)<12;
  }
  public static Bitmap CropSessions(Bitmap strip) {
    var panel=strip.GetPixel(66,74);
    if (Similar(panel,strip.GetPixel(55,74)) || !Similar(panel,strip.GetPixel(66,40))
        || Similar(panel,strip.GetPixel(135,48)) || !Similar(panel,strip.GetPixel(135,72))) return null;
    // Follow the header background up to the first vertical divider. A resized
    // session pane must never leak text from the conversation on its right.
    int edge=70;
    while (edge<strip.Width && Similar(panel,strip.GetPixel(edge,74))) edge++;
    if (edge<250 || edge+3>=strip.Width || Similar(panel,strip.GetPixel(edge+3,38))
        || !Similar(panel,strip.GetPixel(edge-6,55)) || Similar(panel,strip.GetPixel(edge-65,48))) return null;
    int count=(strip.Height-80)/65;
    int avatars=0;
    for(int i=0;i<count;i++) {
      int top=80+65*i, pixels=0;
      var bg=strip.GetPixel(66,top+32);
      for(int y=top+17;y<top+47;y+=3)
        for(int x=77;x<104;x+=3) if(!Similar(bg,strip.GetPixel(x,y))) pixels++;
      if (pixels>25) avatars++;
    }
    if (avatars<2) return null;
    // Only name, preview and time, up to five complete rows. Upscale small text.
    var area=new Rectangle(115,80,edge-121,65*count);
    using (var cropped=strip.Clone(area,PixelFormat.Format32bppRgb))
      return new Bitmap(cropped,area.Width*3,area.Height*3);
  }
  // The session label alone is never enough. Match the same avatar pixels in
  // the refreshed row and in the selected row, excluding badges and borders.
  static string Fingerprint(Bitmap b,Rectangle area) {
    using(var part=b.Clone(area,PixelFormat.Format32bppRgb))
    using(var hash=System.Security.Cryptography.SHA256.Create()) {
      var bits=part.LockBits(new Rectangle(0,0,area.Width,area.Height),ImageLockMode.ReadOnly,PixelFormat.Format32bppRgb);
      try {
        byte[] data=new byte[bits.Stride*area.Height];
        Marshal.Copy(bits.Scan0,data,0,data.Length);
        return Convert.ToBase64String(hash.ComputeHash(data));
      } finally { part.UnlockBits(bits); }
    }
  }
  public static string Avatar(Bitmap b,int i) {
    return Fingerprint(b,new Rectangle(79,101+65*i,22,22));
  }
  [DllImport("user32.dll")] static extern bool ClientToScreen(IntPtr h,ref Point p);
  public static uint LastInteraction() { return InputTick(); }
  public sealed class DraftFrame {
    public bool Selected,Empty,SendReady;
    public int RowY,EditorX,EditorY,SendX,SendY;
    public int ChatLeft,EditorTop;
    public string ChatStamp;
    public bool AtTail;
    public List<ChatBubble> Bubbles;
    public uint VerifiedAt;
    public string Heading;
    public Bitmap Title;
  }
  static bool Highlight(Color c) { return c.G>100 && c.G-c.R>65 && c.G-c.B>30; }
  // Recognize the rounded Qt editor by both sides, its top divider, toolbar
  // and send button. A different theme/layout must fail closed.
  static bool EmptyEditor(Bitmap b,int edge,DraftFrame frame) {
    int w=b.Width,h=b.Height;
    Color bg=b.GetPixel(w-90,h-70);
    if(bg.R<225 || !Similar(bg,b.GetPixel(edge+32,h-70))) return false;
    var button=b.GetPixel(w-65,h-32);
    bool active=Highlight(button);
    if(!active && (button.R<200 || bg.R-button.R<7 || Math.Abs(button.R-button.G)>4))return false;
    if(!Similar(button,b.GetPixel(w-29,h-32)) || !Similar(button,b.GetPixel(w-62,h-41)))return false;
    int label=0,icons=0;
    for(int y=h-44;y<h-23;y++){
      for(int x=w-60;x<w-32;x++)if(active ? b.GetPixel(x,y).R>220 : b.GetPixel(x,y).G<button.G-28)label++;
      for(int x=edge+18;x<edge+150;x++)if(b.GetPixel(x,y).G<bg.G-40)icons++;
    }
    if(label<15 || icons<65 || Similar(bg,b.GetPixel(edge+8,h-80)) || Similar(bg,b.GetPixel(w-13,h-80)))return false;
    int top=h-100;
    for(;top>Math.Max(130,h-420);top--){
      int marks=0;
      for(int x=edge+30;x<w-30;x+=13)if(!Similar(bg,b.GetPixel(x,top)))marks++;
      if(marks>(w-edge-60)/15)break;
    }
    if(top<=Math.Max(130,h-420) || top>h-115)return false;
    frame.EditorTop=top;
    if(active){
      if(Highlight(b.GetPixel(w-75,h-32)) || Highlight(b.GetPixel(w-20,h-32)))return false;
      frame.SendX=w-48;frame.SendY=h-34;
      frame.SendReady=true;
      return false;
    }
    int min=w,max=0,ink=0,hintLeft=w,hintRight=0;
    for(int y=top+5;y<h-52;y++)for(int x=edge+17;x<w-23;x++){
      var c=b.GetPixel(x,y);
      if(Similar(bg,c))continue;
      // After sending, Qt draws a pale voice-input hint beside the caret.
      // Accept only the small fixed hint region with an inactive send button.
      if(x>=edge+22 && x<=edge+142 && y>=top+12 && y<=top+30 &&
          c.G>=195 && Math.Abs(c.G-c.R)<=6 && c.B>=c.G && c.B-c.G<=16){
        hintLeft=Math.Min(hintLeft,x);hintRight=Math.Max(hintRight,x);continue;
      }
      min=Math.Min(min,x);max=Math.Max(max,x);ink++;
      // Otherwise allow only the narrow caret at the start.
      if(max>edge+32 || max-min>1 || ink>50)return false;
    }
    return hintRight==0 || (hintLeft<=edge+26 && hintRight>=edge+134);
  }
  // WinRT OCR can return no words for a short title on a very wide strip.
  // Trim only blank outer columns. Keep every suffix and internal gap, and
  // continue to fingerprint the full, uncropped region on every recheck.
  static Bitmap DraftTitle(Bitmap b,Rectangle area) {
    var bg=b.GetPixel(area.Left,area.Top);
    int left=area.Right, right=area.Left-1;
    for(int x=area.Left;x<area.Right;x++) {
      for(int y=area.Top;y<area.Bottom;y++) {
        if(Similar(bg,b.GetPixel(x,y)))continue;
        left=Math.Min(left,x);right=x;break;
      }
    }
    if(right<left)return null;
    var text=Rectangle.FromLTRB(Math.Max(area.Left,left-3),area.Top,Math.Min(area.Right,right+4),area.Bottom);
    using(var part=b.Clone(text,PixelFormat.Format32bppRgb))
      return new Bitmap(part,text.Width*3,text.Height*3);
  }
  public sealed class ChatBubble {
    public string Direction,Id;
    public Bitmap Image;
    public int Top,Bottom;
  }
  static bool Paper(Color c,bool outgoing) {
    return outgoing ? c.G>=235 && c.R>=128 && c.R<=185 && c.B>=120 && c.B<=185 :
      c.R>=254 && c.G>=254 && c.B>=254;
  }
  // Identify full, avatar-aligned text bubbles, not arbitrary text from the
  // window. Require the bottom bubble to sit just above the editor for replies.
  public static void ChatRegions(Bitmap b,DraftFrame frame) {
    int edge=frame.ChatLeft,w=b.Width,end=frame.EditorTop;
    frame.Bubbles=new List<ChatBubble>();
    if(end<160)return;
    foreach(bool outgoing in new[]{false,true}) {
      int x=outgoing?w-80:edge+72, step=outgoing?-1:1;
      for(int y=82;y<end-26;y++) {
        if(!Paper(b.GetPixel(x,y),outgoing))continue;
        int top=y;
        while(y<end && Paper(b.GetPixel(x,y),outgoing))y++;
        int height=y-top;
        if(top==82 || height<30 || height>280 || y>=end-3)continue;
        int avatar=outgoing?w-58:edge+22, contrast=0;
        for(int yy=top+4;yy<top+30;yy+=4)
          for(int xx=avatar;xx<avatar+28;xx+=4)
            if(!Similar(b.GetPixel(xx,yy),b.GetPixel(edge+7,top+10)))contrast++;
        if(contrast<12)continue;
        int width=0;
        while(width<w-edge-145 && Paper(b.GetPixel(x+step*width,top+6),outgoing))width++;
        if(width<19 || width>=w-edge-145)continue;
        int left=outgoing?x-width+1:x;
        var area=new Rectangle(left,top+4,width,height-8);
        var item=new ChatBubble{Top=top,Bottom=y,Direction=outgoing?"out":"in",Id=Fingerprint(b,area)};
        using(var part=b.Clone(area,PixelFormat.Format32bppRgb)){
          // Colorful cards, stickers and images are not reliable text evidence.
          int colors=0;
          for(int i=0;i<width;i+=2)for(int j=0;j<area.Height;j+=2){
            var c=part.GetPixel(i,j);
            if(!Paper(c,outgoing) && (c.R>c.G+28 || c.B>c.G+28))colors++;
          }
          if(colors<8){
            double zoom=Math.Min(3,2400.0/width);
            item.Image=new Bitmap(part,(int)(width*zoom),(int)(area.Height*zoom));
          }
        }
        frame.Bubbles.Add(item);
      }
    }
    frame.Bubbles.Sort((a,c)=>a.Top.CompareTo(c.Top));
    if(frame.Bubbles.Count>0){
      int gap=end-frame.Bubbles[frame.Bubbles.Count-1].Bottom;
      frame.AtTail=gap>=5 && gap<=28;
    }
  }
  public static DraftFrame InspectDraft(Bitmap b,string anchor,bool title,bool history=false) {
    int w=b.Width,h=b.Height;
    if(w<600 || h<350 || String.IsNullOrEmpty(anchor))return null;
    int edge;
    using(var strip=b.Clone(new Rectangle(0,0,480,Math.Min(405,h)),PixelFormat.Format32bppRgb))
    using(var crop=CropSessions(strip)){
      if(crop==null)return null;
      edge=crop.Width/3+121;
    }
    if(w-edge<345)return null;
    var frame=new DraftFrame();
    frame.ChatLeft=edge;
    for(int i=0;i<Math.Min(5,(h-80)/65);i++){
      if(Avatar(b,i)!=anchor)continue;
      if(frame.RowY!=0)return null;
      frame.RowY=112+65*i;
      frame.Selected=Highlight(b.GetPixel(66,frame.RowY)) && Highlight(b.GetPixel(edge-10,frame.RowY));
    }
    if(frame.RowY==0)return null;
    if(!frame.Selected)return frame;
    var area=new Rectangle(edge+10,38,Math.Min(600,w-edge-150),31);
    frame.Heading=Fingerprint(b,area);
    frame.Empty=EmptyEditor(b,edge,frame);
    if(frame.EditorTop>160){
      frame.ChatStamp=Fingerprint(b,new Rectangle(edge+8,82,w-edge-24,frame.EditorTop-82));
      if(history)ChatRegions(b,frame);
    }
    frame.EditorX=(edge+w)/2;frame.EditorY=h-78;
    if(title)frame.Title=DraftTitle(b,area);
    return frame;
  }
  public static DraftFrame DraftLayout(IntPtr h,int pid,string anchor,bool title,bool history=false) {
    if(!OwnsMainHandle(h,pid) || !IsWindowVisible(h) || IsIconic(h))return null;
    var previous=SetThreadDpiAwarenessContext(GetWindowDpiAwarenessContext(h));
    try {
      Rect r; double scale=GetDpiForWindow(h)/96.0;
      if(scale<1 || scale>3 || !GetClientRect(h,out r) || r.Right<600*scale || r.Bottom<350*scale ||
          (long)r.Right*r.Bottom>20000000)return null;
      using(var raw=new Bitmap(r.Right,r.Bottom,PixelFormat.Format32bppRgb)){
        using(var g=Graphics.FromImage(raw)){
          var dc=g.GetHdc();
          try { if(!PrintWindow(h,dc,3))return null; } finally { g.ReleaseHdc(dc); }
        }
        using(var b=new Bitmap(raw,(int)(r.Right/scale),(int)(r.Bottom/scale)))return InspectDraft(b,anchor,title,history);
      }
    } finally {if(previous!=IntPtr.Zero)SetThreadDpiAwarenessContext(previous);}
  }
  static bool Uninterrupted(IntPtr h,int pid,uint serial) {
    return serial==LastInteraction() && OwnsMainHandle(h,pid) && GetForegroundWindow()==h &&
      IsWindowEnabled(h) && !IsIconic(h) && DraftPalette.Quiet();
  }
  static bool DraftPoint(IntPtr h,int pid,int x,int y,out Point p) {
    var previous=SetThreadDpiAwarenessContext(new IntPtr(-4));
    try {
      double scale=GetDpiForWindow(h)/96.0;
      p=new Point{X=(int)(x*scale),Y=(int)(y*scale)};
      return previous!=IntPtr.Zero && ClientToScreen(h,ref p) && HitMatches(h,pid,p,WindowFromPhysicalPoint(p),false);
    } finally {if(previous!=IntPtr.Zero)SetThreadDpiAwarenessContext(previous);}
  }
  public static bool FocusDraft(IntPtr h,int pid,uint serial,int x,int y) {
    Point p;
    return DraftPoint(h,pid,x,y,out p) && Uninterrupted(h,pid,serial) && ClickVerifiedClient(h,pid,p.X,p.Y)==1;
  }
  public static bool PasteDraft(IntPtr h,int pid,uint serial,string text,string anchor,DraftFrame expected) {
    if(!Uninterrupted(h,pid,serial))return false;
    var check=DraftLayout(h,pid,anchor,false);
    Point p;
    if(check==null || !check.Selected || !check.Empty || check.Heading!=expected.Heading || check.ChatStamp!=expected.ChatStamp ||
        check.EditorX!=expected.EditorX || check.EditorY!=expected.EditorY ||
        !DraftPoint(h,pid,check.EditorX,check.EditorY,out p) || !Uninterrupted(h,pid,serial))return false;
    return DraftPalette.Paste(text,delegate {return Uninterrupted(h,pid,serial) && HitMatches(h,pid,p,WindowFromPhysicalPoint(p),false);})=="paste-requested";
  }
  [DllImport("user32.dll")] static extern IntPtr GetClipboardOwner();
  static bool SameEditor(DraftFrame a,DraftFrame b) {
    return b!=null && b.Selected && b.SendReady && a.Heading==b.Heading && a.ChatStamp==b.ChatStamp &&
      a.EditorX==b.EditorX && a.EditorY==b.EditorY && a.SendX==b.SendX && a.SendY==b.SendY;
  }
  // Ctrl+A/C only in a verified, foreground editor. An unchanged clipboard
  // (including our own paste text) is never proof of the editor contents.
  public static bool ReadBackDraft(IntPtr h,int pid,uint serial,string text,string anchor,DraftFrame expected) {
    if(!SameEditor(expected,DraftLayout(h,pid,anchor,false)) || !FocusDraft(h,pid,serial,expected.EditorX,expected.EditorY))return false;
    Thread.Sleep(65);
    if(!Uninterrupted(h,pid,serial) || !DraftPalette.Quiet() || GetAsyncKeyState(65)<0 || GetAsyncKeyState(67)<0)return false;
    uint before=GetClipboardSequenceNumber();
    var keys=new[]{Key(17,false),Key(65,false),Key(65,true),Key(67,false),Key(67,true),Key(17,true)};
    int size=Marshal.SizeOf(typeof(Input));
    uint n=SendInput(6,keys,size);
    if(n!=6) {
      if(n>0)SendInput(3,new[]{keys[2],keys[4],keys[5]},size);
      return false;
    }
    uint copiedAt=LastInteraction();
    for(int i=0;i<25 && before==GetClipboardSequenceNumber();i++) Thread.Sleep(20);
    Thread.Sleep(50);
    uint after=GetClipboardSequenceNumber();
    if(before==after || WindowProcess(GetClipboardOwner())!=pid || !Uninterrupted(h,pid,copiedAt))return false;
    var data=System.Windows.Forms.Clipboard.GetDataObject();
    if(data==null || data.GetDataPresent("FileDrop") || data.GetDataPresent("Bitmap"))return false;
    var value=data.GetData("UnicodeText") as string;
    if(!Uninterrupted(h,pid,copiedAt) || after!=GetClipboardSequenceNumber())return false;
    if(value==null || !String.Equals(value.Replace("\r\n","\n"),text.Replace("\r\n","\n"),StringComparison.Ordinal)){
      // Deselect the user's unrelated draft so later typing does not replace it.
      FocusDraft(h,pid,copiedAt,expected.EditorX,expected.EditorY);
      return false;
    }
    expected.VerifiedAt=copiedAt;
    return true;
  }
  public static int ClickDraftSend(IntPtr h,int pid,uint serial,string anchor,DraftFrame expected) {
    Point point;
    if(serial!=expected.VerifiedAt || !SameEditor(expected,DraftLayout(h,pid,anchor,false)) ||
       !DraftPoint(h,pid,expected.SendX,expected.SendY,out point) || !Uninterrupted(h,pid,serial))return -1;
    return ClickVerifiedClient(h,pid,point.X,point.Y);
  }
  public static byte[] Pixels(Bitmap image,bool chat=false) {
    var locked=image.LockBits(new Rectangle(0,0,image.Width,image.Height),ImageLockMode.ReadOnly,PixelFormat.Format32bppArgb);
    try {
      var data=new byte[locked.Stride*image.Height];
      Marshal.Copy(locked.Scan0,data,0,data.Length);
      // Increase contrast on the lighter second line without amplifying
      // timestamps next to names. Account for both light and dark rows.
      for (int y=0;y<image.Height;y++) {
        int start=y*locked.Stride, bg=data[start+1];
        if(chat) {
          for(int j=start;j<start+locked.Stride;j+=4){
            int shade=Math.Min(255,(int)data[j+1]+8);
            data[j]=data[j+1]=data[j+2]=(byte)shade;
          }
          continue;
        }
        // White text on a selected green row has much more contrast in red.
        int red=data[start+2];
        if(bg-red>65 && bg-data[start]>30) {
          for(int j=start;j<start+locked.Stride;j+=4){
            int ink=255-Math.Max(0,data[j+2]-red);
            data[j]=data[j+1]=data[j+2]=(byte)ink;
          }
          continue;
        }
        if (y%195<99) continue;
        for (int j=start;j<start+locked.Stride;j+=4) {
          int ink=Math.Max(0,255-Math.Abs(data[j+1]-bg)*3);
          data[j]=data[j+1]=data[j+2]=(byte)ink;
        }
      }
      return data;
    } finally { image.UnlockBits(locked); image.Dispose(); }
  }
  [DllImport("user32.dll")] static extern bool IsWindowEnabled(IntPtr h);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern IntPtr SendMessageTimeout(IntPtr h,uint message,IntPtr buttons,IntPtr coords,uint flags,uint timeout,out UIntPtr result);
  [DllImport("user32.dll")] public static extern bool FlashWindow(IntPtr h, bool invert);
  [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr h);
  [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
  public static string ClassName(IntPtr h) {
    var text = new StringBuilder(256); GetClassName(h, text, text.Capacity); return text.ToString();
  }
  public static bool OwnsMainHandle(IntPtr h, int pid) {
    int actual; GetWindowThreadProcessId(h, out actual);
    return h != IntPtr.Zero && actual == pid && GetAncestor(h, 2) == h && GetWindow(h, 4) == IntPtr.Zero;
  }
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern int GetWindowText(IntPtr h, StringBuilder s, int max);
  public static string WindowText(IntPtr h) {
    var text = new StringBuilder(512);
    GetWindowText(h, text, text.Capacity);
    return text.ToString();
  }
  public static IntPtr[] ProcessWindows(int pid) {
    var windows = new List<IntPtr>();
    EnumWindows((h, unused) => {
      int actual;
      if (GetWindowThreadProcessId(h, out actual) != 0 && actual == pid) windows.Add(h);
      return true;
    }, IntPtr.Zero);
    return windows.ToArray();
  }
  static bool IsSearchWindow(IntPtr h, IntPtr main, int pid) {
    int actual;
    if (h == IntPtr.Zero || GetWindowThreadProcessId(h, out actual) == 0 || actual != pid) return false;
    if (GetAncestor(h, 3) == main) return true;
    // WeChat Qt search can be an unowned tool window in the same process.
    // PowerShell has already matched the exact UIA search result at this point.
    if (GetForegroundWindow() != main) return false;
    var windowClass = ClassName(GetAncestor(h, 2));
    return System.Text.RegularExpressions.Regex.IsMatch(windowClass, @"^Qt[0-9]+QWindowToolSaveBits$");
  }
  public static bool SearchHasForeground(IntPtr main, int pid) {
    return OwnsMainHandle(main, pid) && IsSearchWindow(GetForegroundWindow(), main, pid);
  }
  public static bool OpenSelectedSearchResult(IntPtr main, int pid) {
    if (!SearchHasForeground(main, pid)) return false;
    foreach (int key in new[] { 0x10, 0x11, 0x12, 0x5B, 0x5C, 0x0D }) {
      if ((GetAsyncKeyState(key) & 0x8000) != 0) return false;
    }
    var keys = new[] { Key(0x0D, false), Key(0x0D, true) };
    int size = Marshal.SizeOf(typeof(Input));
    uint sent = SendInput(2, keys, size);
    if (sent == 1) SendInput(1, new[] { keys[1] }, size);
    return sent == 2;
  }
  static bool HitMatches(IntPtr main, int pid, Point physical, IntPtr hit, bool searchPopup) {
    int actual;
    return hit != IntPtr.Zero && OwnsMainHandle(main, pid) && IsWindowEnabled(main) &&
      (searchPopup ? SearchHasForeground(main, pid) && IsSearchWindow(hit, main, pid)
                   : GetForegroundWindow() == main && GetAncestor(hit, 2) == main) &&
      WindowFromPhysicalPoint(physical) == hit &&
      GetWindowThreadProcessId(hit, out actual) != 0 && actual == pid && IsWindowEnabled(hit);
  }
  static bool MouseMessage(IntPtr h,uint msg,int buttons,IntPtr coords) {
    UIntPtr result;
    return SendMessageTimeout(h,msg,new IntPtr(buttons),coords,0x23,1200,out result) != IntPtr.Zero;
  }
  // -1: no button press; 0: dispatch outcome unknown; 1: down and up delivered once to the same HWND.
  public static int ClickVerifiedClient(IntPtr main,int pid,int physicalX,int physicalY) {
    return ClickVerifiedClient(main,pid,physicalX,physicalY,false);
  }
  public static int ClickVerifiedSearchResult(IntPtr main,int pid,int physicalX,int physicalY) {
    return ClickPhysical(main,pid,physicalX,physicalY,false,IntPtr.Zero);
  }
  public static int ClickQuoteItem(IntPtr main,int pid,int x,int y,IntPtr menu) {
    if (menu == IntPtr.Zero) return -1;
    return ClickPhysical(main,pid,x,y,false,menu);
  }
  [DllImport("user32.dll")] public static extern uint GetDpiForWindow(IntPtr h);
  [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr h,out Rect rect);
  [DllImport("user32.dll")] static extern uint GetClipboardSequenceNumber();
  // This palette never takes focus or selects a contact. The user must click
  // in the lower chat pane and separately confirm the paste with the mouse.
  public sealed class DraftPalette : System.Windows.Forms.Form {
    protected override bool ShowWithoutActivation { get { return true; } }
    protected override System.Windows.Forms.CreateParams CreateParams {
      get { var p=base.CreateParams; p.ExStyle |= 0x08000000; return p; }
    }
    protected override void WndProc(ref System.Windows.Forms.Message m) {
      if (m.Msg==0x21) { m.Result=new IntPtr(3); return; } // MA_NOACTIVATE
      base.WndProc(ref m);
    }
    static bool Ready(IntPtr h,int pid) {
      return GetForegroundWindow()==h && OwnsMainHandle(h,pid) && IsWindowEnabled(h) &&
        IsWindowVisible(h) && !IsIconic(h);
    }
    static bool Down(int key) { return GetAsyncKeyState(key)<0; }
    static bool InChat(IntPtr h,int pid,Point screen) {
      if (!HitMatches(h,pid,screen,WindowFromPhysicalPoint(screen),false)) return false;
      var previous=SetThreadDpiAwarenessContext(GetWindowDpiAwarenessContext(h));
      try {
        Rect bounds;
        if (!PhysicalToLogicalPointForPerMonitorDPI(h,ref screen) || !ScreenToClient(h,ref screen) || !GetClientRect(h,out bounds)) return false;
        return screen.X>bounds.Right/2 && screen.X<bounds.Right && screen.Y>bounds.Bottom*2/3 && screen.Y<bounds.Bottom;
      } finally { if (previous!=IntPtr.Zero) SetThreadDpiAwarenessContext(previous); }
    }
    public static bool Quiet() {
      foreach(int key in new int[]{1,2,4,16,17,18,91,92,86,13}) if(Down(key)) return false;
      return true;
    }
    public static string Run(IntPtr h,int pid,string body) {
      Rect rect;
      if(!Ready(h,pid) || !GetWindowRect(h,out rect)) return "canceled";
      using(var form=new DraftPalette())
      using(var timer=new System.Windows.Forms.Timer()) {
        form.FormBorderStyle=System.Windows.Forms.FormBorderStyle.None;
        form.StartPosition=System.Windows.Forms.FormStartPosition.Manual;
        form.ShowInTaskbar=false; form.TopMost=true;
        form.BackColor=Color.FromArgb(241,249,245);
        form.Font=new Font("Microsoft YaHei UI",10,FontStyle.Regular,GraphicsUnit.Point);
        var work=System.Windows.Forms.Screen.FromHandle(h).WorkingArea;
        int unit=Math.Max(23,form.Font.Height+5), width=unit*22;
        form.SetBounds(Math.Max(work.Left,Math.Min(work.Right-width,rect.Right-width-16)),
          Math.Max(work.Top,Math.Min(work.Bottom-unit*6,rect.Top+unit*4)),width,unit*5);
        var guide=new System.Windows.Forms.Label {Text="请核对聊天对象，点击微信下方输入框的右半部，再点填入。",UseMnemonic=false};
        guide.SetBounds(10,5,width-20,unit);
        var sample=new System.Windows.Forms.Label {Text=body.Replace("\r"," ").Replace("\n"," "),UseMnemonic=false,AutoEllipsis=true,BackColor=Color.White};
        sample.SetBounds(10,unit+5,width-20,unit);
        var notice=new System.Windows.Forms.Label {Text="会替换剪贴板内容。仅粘贴文字，发送请在微信中操作。"};
        notice.SetBounds(10,2*unit+5,width-20,unit);
        var cancel=new System.Windows.Forms.Label {Text="取消",TextAlign=ContentAlignment.MiddleCenter,BackColor=Color.Gainsboro};
        var paste=new System.Windows.Forms.Label {Text="填入当前输入框",TextAlign=ContentAlignment.MiddleCenter,ForeColor=Color.White};
        cancel.SetBounds(width-unit*13,unit*3+8,unit*5,unit+6);
        paste.SetBounds(width-unit*7-10,unit*3+8,unit*7,unit+6);
        form.Controls.AddRange(new System.Windows.Forms.Control[]{guide,sample,notice,cancel,paste});
        bool ready=false, pressed=Down(1), confirmed=false;
        Point chosen=new Point();
        Action<bool> arm=delegate(bool enabled) {
          ready=enabled;
          paste.BackColor=ready?Color.FromArgb(0,153,86):Color.Gray;
        };
        arm(false);
        cancel.MouseClick+=delegate { form.Close(); };
        paste.MouseClick+=delegate(object sender,System.Windows.Forms.MouseEventArgs e) {
          if (e.Button!=System.Windows.Forms.MouseButtons.Left || !ready) return;
          confirmed=true; form.Close();
        };
        var until=DateTime.UtcNow.AddSeconds(55);
        timer.Interval=15;
        timer.Tick+=delegate {
          if(!Ready(h,pid) || DateTime.UtcNow>=until || Down(27)) { form.Close(); return; }
          bool down=Down(1);
          if(down && !pressed && !form.Bounds.Contains(System.Windows.Forms.Cursor.Position)) {
            arm(GetPhysicalCursorPos(out chosen) && InChat(h,pid,chosen));
          }
          pressed=down;
        };
        form.Show();
        timer.Start();
        while(form.Visible) { System.Windows.Forms.Application.DoEvents(); Thread.Sleep(6); }
        timer.Stop();
        if(!confirmed || !Ready(h,pid) || !Quiet() || !InChat(h,pid,chosen)) return "canceled";
        return Paste(body,delegate {return Ready(h,pid) && InChat(h,pid,chosen);});
      }
    }
    public static string Paste(string body,Func<bool> current) {
        System.Windows.Forms.Clipboard.SetText(body,System.Windows.Forms.TextDataFormat.UnicodeText);
        uint sequence=GetClipboardSequenceNumber();
        if(!String.Equals(System.Windows.Forms.Clipboard.GetText(),body,StringComparison.Ordinal) ||
            !Quiet() || !current() || sequence!=GetClipboardSequenceNumber()) return "canceled";
        // One paste chord only. Newlines stay in the clipboard; never type Return.
        var keys=new[]{Key(17,false),Key(86,false),Key(86,true),Key(17,true)};
        int size=Marshal.SizeOf(typeof(Input));
        uint n=SendInput(4,keys,size);
        if(n>0 && n<4) SendInput(2,new[]{keys[2],keys[3]},size);
        return n==4 ? "paste-requested" : "unconfirmed";
    }
  }
  // Qt exposes the entire message row as one UIA item. As in wechat_observe.rs,
  // infer direction only from the avatar slots, never from message order.
  static bool SlotVisible(IntPtr main,int x,int y,int width,int height) {
    for (int i=0;i<width;i+=2) for (int j=0;j<height;j+=2) {
      IntPtr hit=WindowFromPhysicalPoint(new Point { X=x+i, Y=y+j });
      if (hit!=main && GetAncestor(hit,2)!=main) return false;
    }
    return true;
  }
  static int SlotColors(int x,int y,int width,int height) {
    using (var bitmap=new System.Drawing.Bitmap(width,height)) {
      using (var dc=System.Drawing.Graphics.FromImage(bitmap)) {
        dc.CopyFromScreen(x,y,0,0,bitmap.Size,System.Drawing.CopyPixelOperation.SourceCopy);
      }
      var colors=new HashSet<int>();
      for (int i=0;i<width;i+=2) for (int j=0;j<height;j+=2) {
        colors.Add(bitmap.GetPixel(i,j).ToArgb());
        if (colors.Count>=20) return 20;
      }
      return colors.Count;
    }
  }
  public static string BubbleDirection(IntPtr main,int left,int top,int right,int bottom) {
    try {
      int dpi=(int)GetDpiForWindow(main);
      if (dpi<96 || dpi>240) return null;
      Func<int,int> scale=n=>(n*dpi+48)/96;
      if (right-left<scale(180) || bottom-top<scale(38)) return null;
      int x1=left+scale(20), x2=right-scale(52), y=top+scale(6);
      int w=scale(52)-scale(20), h=scale(38)-scale(6);
      if (!SlotVisible(main,x1,y,w,h) || !SlotVisible(main,x2,y,w,h)) return "covered";
      int a=SlotColors(x1,y,w,h), b=SlotColors(x2,y,w,h);
      if (!SlotVisible(main,x1,y,w,h) || !SlotVisible(main,x2,y,w,h)) return "covered";
      return AvatarSide(a,b);
    } catch (Exception) { /* Missing DPI support or an unavailable display. */ }
    return null;
  }
  [DllImport("user32.dll")] static extern bool GetWindowDisplayAffinity(IntPtr h,out uint affinity);
  [DllImport("gdi32.dll")] static extern int SelectClipRgn(IntPtr dc,IntPtr region);
  [DllImport("gdi32.dll")] static extern bool DeleteObject(IntPtr obj);

  // The history reader can run behind another application. Ask the authorized
  // client to paint the paired avatar slots together for a verified viewport.
  // Never sample the desktop through an occluder or return pixel data.
  public static string[] HistoryBubbleDirections(IntPtr main,int[] rows) {
    if (rows==null || rows.Length==0 || rows.Length%4!=0 || rows.Length>512) return null;
    try {
      uint affinity;
      Rect bounds;
      Point origin=new Point();
      int dpi=(int)GetDpiForWindow(main);
      if (main==IntPtr.Zero || !IsWindowVisible(main) || IsIconic(main) || dpi<96 || dpi>240 ||
          (GetWindowDisplayAffinity(main,out affinity) && affinity!=0) ||
          !GetClientRect(main,out bounds) || !ScreenToClient(main,ref origin) ||
          bounds.Right<=0 || bounds.Bottom<=0 || (long)bounds.Right*bounds.Bottom>24000000) return null;
      Func<int,int> scale=n=>(n*dpi+48)/96;
      int w=scale(52)-scale(20),h=scale(38)-scale(6);
      var slots=new System.Drawing.Rectangle[rows.Length/2];
      using (var mask=new System.Drawing.Region()) {
        mask.MakeEmpty();
        int width=0,height=0;
        for (int i=0;i<rows.Length;i+=4) {
          int left=rows[i]+origin.X,top=rows[i+1]+origin.Y,right=rows[i+2]+origin.X;
          if (left<0 || top<0 || right>bounds.Right || rows[i+3]+origin.Y>bounds.Bottom ||
              right-left<scale(180) || rows[i+3]-rows[i+1]<scale(38)) continue;
          var a=new System.Drawing.Rectangle(left+scale(20),top+scale(6),w,h);
          var b=new System.Drawing.Rectangle(right-scale(52),a.Y,w,h);
          slots[i/2]=a; slots[i/2+1]=b;
          mask.Union(a); mask.Union(b);
          width=Math.Max(width,b.Right); height=Math.Max(height,b.Bottom);
        }
        if (width<=0 || height<=0) return null;
        // Some renderers acknowledge PW_RENDERFULLCONTENT but paint a
        // blank surface. Retry that viewport with plain PW_CLIENTONLY.
        foreach (uint flags in new uint[]{3,1})
        using (var bitmap=new System.Drawing.Bitmap(width,height,System.Drawing.Imaging.PixelFormat.Format24bppRgb)) {
          using (var graphics=System.Drawing.Graphics.FromImage(bitmap)) {
            graphics.Clear(System.Drawing.Color.Magenta);
            IntPtr region=mask.GetHrgn(graphics);
            try {
              IntPtr dc=graphics.GetHdc();
              try {
                if (SelectClipRgn(dc,region)<=1) return null;
                if (!PrintWindow(main,dc,flags)) continue;
              } finally { graphics.ReleaseHdc(dc); }
            } finally { DeleteObject(region); }
          }
          Point check=new Point(); Rect size;
          if (!ScreenToClient(main,ref check) || check.X!=origin.X || check.Y!=origin.Y ||
              !GetClientRect(main,out size) || size.Right!=bounds.Right || size.Bottom!=bounds.Bottom ||
              !IsWindowVisible(main) || IsIconic(main)) return null;
          var sides=new string[rows.Length/4];
          bool textured=false;
          for (int i=0;i<sides.Length;i++) {
            if (slots[i*2].IsEmpty) continue;
            int a=RenderedSlotColors(bitmap,slots[i*2]), b=RenderedSlotColors(bitmap,slots[i*2+1]);
            if (a>4 || b>4) textured=true;
            sides[i]=AvatarSide(a,b);
          }
          if (textured) return sides;
        }
        return null;
      }
    } catch (Exception) { return null; }
  }
  static int RenderedSlotColors(System.Drawing.Bitmap bitmap,System.Drawing.Rectangle slot) {
    var colors=new HashSet<int>();
    for (int y=slot.Top;y<slot.Bottom;y+=2) for (int x=slot.Left;x<slot.Right;x+=2) {
      int color=bitmap.GetPixel(x,y).ToArgb();
      if (color==System.Drawing.Color.Magenta.ToArgb()) return 0;
      if (colors.Count<20) colors.Add(color);
    }
    return colors.Count;
  }
  static string AvatarSide(int left,int right) {
    if (left>=20 && right>=1 && right<=4) return "incoming";
    if (right>=20 && left>=1 && left<=4) return "outgoing";
    return null;
  }
  [DllImport("user32.dll")] static extern IntPtr GetDC(IntPtr hwnd);
  [DllImport("user32.dll")] static extern int ReleaseDC(IntPtr hwnd,IntPtr dc);
  [DllImport("gdi32.dll")] static extern bool BitBlt(IntPtr dst,int x,int y,int w,int h,IntPtr src,int sx,int sy,uint op);

  // Read only the inside of one verified Qt image row from the WeChat client DC.
  // Avoid the avatar columns, the clipboard, the full desktop and the image viewer.
  public static string ImagePreview(IntPtr main,int left,int top,int right,int bottom,string side) {
    try {
      int dpi=(int)GetDpiForWindow(main);
      if (dpi<96 || dpi>240 || (side!="incoming" && side!="outgoing")) return null;
      Func<int,int> scale=n=>(n*dpi+48)/96;
      int inset=scale(64), w=Math.Min(right-left-2*inset,scale(320)), h=bottom-top;
      if (w<scale(36) || h<scale(36) || h>scale(400)) return null;
      bool outgoing=side=="outgoing";
      int x=outgoing?right-inset-w:left+inset;
      Point p=new Point { X=x,Y=top }; Rect bounds;
      if (!ScreenToClient(main,ref p) || !GetClientRect(main,out bounds) || p.X<0 || p.Y<0 ||
          p.X+w>bounds.Right || p.Y+h>bounds.Bottom || !SlotVisible(main,x,top,w,h)) return null;
      using (var row=new System.Drawing.Bitmap(w,h,System.Drawing.Imaging.PixelFormat.Format24bppRgb)) {
        using (var graphics=System.Drawing.Graphics.FromImage(row)) {
          IntPtr dc=graphics.GetHdc(), src=GetDC(main);
          try {
            if (src==IntPtr.Zero || !BitBlt(dc,0,0,w,h,src,p.X,p.Y,0x00cc0020)) return null;
          } finally {
            if (src!=IntPtr.Zero) ReleaseDC(main,src);
            graphics.ReleaseHdc(dc);
          }
        }
        Point check=new Point { X=x,Y=top };
        if (!ScreenToClient(main,ref check) || check.X!=p.X || check.Y!=p.Y ||
            !SlotVisible(main,x,top,w,h) || BubbleDirection(main,left,top,right,bottom)!=side) return null;
        return CropPreview(row,outgoing,dpi);
      }
    } catch (Exception) { return null; }
  }
  // The image is the bottom block, aligned to the sender's side. Stop at
  // the background gap above it so a group member's name stays out of the JPEG.
  public static string CropPreview(System.Drawing.Bitmap row,bool outgoing,int dpi) {
    int w=row.Width,h=row.Height, min=16*dpi/96;
    int bg=row.GetPixel(w/2,h-2).ToArgb();
    int left=w,right=-1,top=h,bottom=-1;
    for (int y=h-1;y>=0;y--) {
      int first=w,last=-1;
      for (int x=0;x<w;x++) {
        if (row.GetPixel(x,y).ToArgb()==bg) continue;
        first=Math.Min(first,x); last=x;
      }
      if (last<0) {
        if (bottom>=0 || h-y>min*2) break;
        continue;
      }
      if (bottom<0) bottom=y;
      top=y; left=Math.Min(left,first); right=Math.Max(right,last);
    }
    int width=right-left+1,height=bottom-top+1;
    if (width<min || height<min || left<1 || right>=w-1 || top<1 || bottom>=h-1 ||
        (outgoing?w-1-right:left)>min*2) return null;
    double ratio=Math.Min(1.0,320.0/Math.Max(width,height));
    using (var thumb=new System.Drawing.Bitmap((int)(width*ratio),(int)(height*ratio))) {
      using (var graphics=System.Drawing.Graphics.FromImage(thumb)) {
        graphics.DrawImage(row,new System.Drawing.Rectangle(0,0,thumb.Width,thumb.Height),
            left,top,width,height,System.Drawing.GraphicsUnit.Pixel);
      }
      using (var stream=new System.IO.MemoryStream()) {
        thumb.Save(stream,System.Drawing.Imaging.ImageFormat.Jpeg);
        return "data:image/jpeg;base64,"+Convert.ToBase64String(stream.ToArray());
      }
    }
  }
  public static int RightClickBubble(IntPtr main,int pid,int physicalX,int physicalY) {
    return ClickPhysical(main,pid,physicalX,physicalY,true,IntPtr.Zero);
  }
  static int ClickPhysical(IntPtr main,int pid,int physicalX,int physicalY,bool right,IntPtr menu) {
    Point screen = new Point { X=physicalX, Y=physicalY };
    Point previous;
    IntPtr hit=WindowFromPhysicalPoint(screen);
    if ((menu != IntPtr.Zero && GetAncestor(hit,2) != menu) ||
        !HitMatches(main,pid,screen,hit,!right) || !GetPhysicalCursorPos(out previous) ||
        ((GetAsyncKeyState(1) | GetAsyncKeyState(2)) & 0x8000) != 0) return -1;
    if (WxTyping.Blocked() || !SetPhysicalCursorPos(physicalX,physicalY)) return -1;
    Point current;
    try {
      if ((menu != IntPtr.Zero && GetAncestor(hit,2) != menu) ||
          !HitMatches(main,pid,screen,hit,!right) || !GetPhysicalCursorPos(out current) ||
          current.X != physicalX || current.Y != physicalY) return -1;
      var events=new [] {
        new Input { data = new InputData { mouse = new MouseInput { flags = right ? 8u : 2u } } },
        new Input { data = new InputData { mouse = new MouseInput { flags = right ? 16u : 4u } } }
      };
      int size=Marshal.SizeOf(typeof(Input));
      if (WxTyping.Blocked()) return -1;
      uint sent=SendInput(2,events,size);
      if (sent == 1) SendInput(1,new[] { events[1] },size);
      return sent == 2 ? 1 : sent == 0 ? -1 : 0;
    } finally {
      if (GetPhysicalCursorPos(out current) && current.X == physicalX && current.Y == physicalY)
        SetPhysicalCursorPos(previous.X, previous.Y);
    }
  }
  static int ClickVerifiedClient(IntPtr main,int pid,int physicalX,int physicalY,bool searchPopup) {
    Point screen = new Point { X=physicalX, Y=physicalY };
    IntPtr hit=WindowFromPhysicalPoint(screen), previousDpi=IntPtr.Zero;
    bool pressed=false;
    try {
      if (!HitMatches(main,pid,screen,hit,searchPopup)) return -1;
      Point client=screen;
      try {
        previousDpi=SetThreadDpiAwarenessContext(GetWindowDpiAwarenessContext(hit));
        if (previousDpi == IntPtr.Zero || !PhysicalToLogicalPointForPerMonitorDPI(hit,ref client)) return -1;
      } catch (EntryPointNotFoundException) {
        if (!PhysicalToLogicalPoint(hit,ref client)) return -1;
      }
      Rect bounds;
      if (!ScreenToClient(hit,ref client) || !GetClientRect(hit,out bounds) ||
          client.X < 0 || client.Y < 0 || client.X >= bounds.Right || client.Y >= bounds.Bottom ||
          client.X > 32767 || client.Y > 32767) return -1;
      IntPtr coords=new IntPtr((client.Y << 16) | client.X);
      if (WxTyping.Blocked() || !MouseMessage(hit,0x0200,0,coords) || !HitMatches(main,pid,screen,hit,searchPopup)) return -1;
      // The hover message can take 1.2s. Stop here, never between down and up.
      if (WxTyping.Blocked()) return -1;
      pressed=true;
      if (!MouseMessage(hit,0x0201,1,coords)) return 0;
      if (!HitMatches(main,pid,screen,hit,searchPopup)) { MouseMessage(hit,0x001F,0,IntPtr.Zero); return 0; }
      return MouseMessage(hit,0x0202,0,coords) ? 1 : 0;
    } catch { return pressed ? 0 : -1; }
    finally { if (previousDpi != IntPtr.Zero) SetThreadDpiAwarenessContext(previousDpi); }
  }
  public class ProcessIdentity {
    public int Id;
    public uint SessionId;
    public string Path;
    public DateTime StartTime;
    public IntPtr MainWindowHandle;
  }
  [DllImport("kernel32.dll")] static extern IntPtr OpenProcess(uint access, bool inherit, int pid);
  [DllImport("kernel32.dll")] static extern bool CloseHandle(IntPtr handle);
  [DllImport("kernel32.dll")] static extern bool ProcessIdToSessionId(int pid, out uint session);
  [DllImport("kernel32.dll", CharSet=CharSet.Unicode)] static extern bool QueryFullProcessImageName(IntPtr process, uint flags, StringBuilder path, ref int size);
  [DllImport("kernel32.dll")] static extern bool GetProcessTimes(IntPtr process, out long created, out long exited, out long kernel, out long user);
  public static ProcessIdentity Identity(int pid) {
    var h = OpenProcess(0x1000, false, pid); // PROCESS_QUERY_LIMITED_INFORMATION
    if (h == IntPtr.Zero) return null;
    try {
      uint session; long created, exited, kernel, user;
      var path = new StringBuilder(32768); int size = path.Capacity;
      if (!ProcessIdToSessionId(pid, out session) || !GetProcessTimes(h, out created, out exited, out kernel, out user)
          || !QueryFullProcessImageName(h, 0, path, ref size)) return null;
      var windows = MainHandles(pid, true);
      return new ProcessIdentity { Id=pid, SessionId=session, Path=path.ToString(),
        StartTime=DateTime.FromFileTimeUtc(created), MainWindowHandle=windows.Length > 0 ? windows[0] : IntPtr.Zero };
    } finally { CloseHandle(h); }
  }
  static bool IsWechatClass(string name) {
    return name == "WeChatMainWndForPC" || name == "WeChatLoginWndForPC" || name == "mmui::MainWindow" ||
      name == "mmui::LoginWindow" || System.Text.RegularExpressions.Regex.IsMatch(name, @"^Qt\d+QWindow");
  }
  public static int[] MainWindowProcesses(bool visible) {
    var owners = new HashSet<int>();
    EnumWindows((h, unused) => {
      if (IsWindowVisible(h) == visible && GetWindow(h, 4) == IntPtr.Zero && IsWechatClass(ClassName(h)))
        owners.Add(WindowProcess(h));
      return true;
    }, IntPtr.Zero);
    return new List<int>(owners).ToArray();
  }
  public static IntPtr[] MainHandles(int pid, bool visible) {
    var windows = new List<IntPtr>();
    EnumWindows((h, unused) => { if (IsWindowVisible(h) == visible && OwnsMainHandle(h, pid)) windows.Add(h); return true; }, IntPtr.Zero);
    return windows.ToArray();
  }
}
'@
[void][WxWindow]::SetProcessDPIAware()
$validSignatures = @{}
function Is-Official($proc) {
    if (!$proc -or $proc.SessionId -ne [Diagnostics.Process]::GetCurrentProcess().SessionId) { return $false }
    $exe = $proc.Path
    if (!$exe -or [IO.Path]::GetFileName($exe) -notin 'Weixin.exe','WeChat.exe') { return $false }
    if (!$validSignatures.ContainsKey($exe)) {
        $signature = Get-AuthenticodeSignature -LiteralPath $exe
        $publisher = if ($signature.SignerCertificate) { $signature.SignerCertificate.GetNameInfo('SimpleName', $false) }
        $validSignatures[$exe] = $signature.Status -eq 'Valid' -and $publisher -in @(
            'Tencent Technology (Shenzhen) Company Limited', 'Tencent Technology (Shenzhen) Co., Ltd.',
            'Shenzhen Tencent Computer Systems Company Limited', '腾讯科技（深圳）有限公司', '深圳市腾讯计算机系统有限公司'
        )
    }
    return $validSignatures[$exe]
}
function Get-Identity($proc, [IntPtr]$handle) {
    return @{pid=$proc.Id; started=[string]$proc.StartTime.ToUniversalTime().Ticks; hwnd=[string]$handle.ToInt64()}
}
function Resolve-Grant($grant) {
    if (!$grant -or [string]$grant.hwnd -notmatch '^\d{1,19}$') { return }
    $proc = [WxWindow]::Identity([int]$grant.pid)
    if (!(Is-Official $proc) -or [string]$proc.StartTime.ToUniversalTime().Ticks -ne $grant.started) { return }
    $handle = [IntPtr]([long]$grant.hwnd)
    if ([WxWindow]::OwnsMainHandle($handle, $proc.Id)) { return $handle }
}
function Get-WechatWindowProcesses([bool]$visible) {
    foreach ($owner in [WxWindow]::MainWindowProcesses($visible)) {
        $proc = [WxWindow]::Identity($owner)
        if ($proc -and [IO.Path]::GetFileName($proc.Path) -in 'Weixin.exe','WeChat.exe') { $proc }
    }
}
function Get-Candidates {
    foreach ($proc in @(Get-WechatWindowProcesses $true)) {
        foreach ($handle in [WxWindow]::MainHandles($proc.Id,$true)) {
            $className = [WxWindow]::ClassName($handle)
            if ($className -notin 'WeChatMainWndForPC','WeChatLoginWndForPC','mmui::MainWindow','mmui::LoginWindow') {
                if ($className -notmatch '^Qt\d+QWindow' -or $handle -ne $proc.MainWindowHandle) { continue }
            }
            if (Is-Official $proc) { Get-Identity $proc $handle }
        }
    }
}
function Get-ShellTrayRoot([string]$class) {
    $handle=[WxWindow]::FindWindow($class,[IntPtr]::Zero)
    if (!$handle -or ![WxWindow]::IsWindowVisible($handle)) { return }
    $shell=[WxWindow]::Identity([WxWindow]::WindowProcess($handle))
    if (!$shell -or $shell.SessionId -ne [Diagnostics.Process]::GetCurrentProcess().SessionId -or
        $shell.Path -ine (Join-Path $env:SystemRoot 'explorer.exe')) { return }
    return [Windows.Automation.AutomationElement]::FromHandle($handle)
}

function Get-TrayWechatIcon {
    $ae=[Windows.Automation.AutomationElement]
    foreach ($class in 'Shell_TrayWnd','TopLevelWindowForOverflowXamlIsland','NotifyIconOverflowWindow') {
        $root=Get-ShellTrayRoot $class
        if (!$root) { continue }
        $pidForTray=$root.Current.ProcessId
        foreach ($button in $root.FindAll('Descendants',(Property-Is $ae::ControlTypeProperty ([Windows.Automation.ControlType]::Button)))) {
            $item=$button.Current
            if ($item.ProcessId -eq $pidForTray -and $item.IsEnabled -and !$item.IsOffscreen -and
                $item.AutomationId -ceq 'NotifyItemIcon' -and $item.Name.Trim() -in '微信','WeChat','Weixin') {
                $button
            }
        }
    }
}

function Open-WechatTrayWindow($grant) {
    $handle=Resolve-Grant $grant
    if (!$handle) { return $false }
    if ([WxWindow]::IsWindowVisible($handle)) { return $true }
    # The Win10 overflow button is often absent from UIA. Only open the granted window.
    if ([Environment]::OSVersion.Version.Build -lt 22000 -and $request.action -in 'read-chat','directory','read') {
        if (Open-ClassicWechatTray @($grant)) { return $true }
    }
    $ae=[Windows.Automation.AutomationElement]
    $expanded=$false
    for ($attempt=0;$attempt -lt 5;$attempt++) {
        try {
            $icons=@(Get-TrayWechatIcon)
            if ($icons.Count -gt 1 -or (Resolve-Grant $grant) -ne $handle) { return $false }
            if ($icons.Count -eq 1) {
                $invoke=$null
                if (!$icons[0].TryGetCurrentPattern([Windows.Automation.InvokePattern]::Pattern,[ref]$invoke)) { return $false }
                Assert-WechatKeyboardIdle
                $invoke.Invoke()
                return $true
            }
            if (!$expanded) {
                $root=Get-ShellTrayRoot 'Shell_TrayWnd'
                if ($root) {
                    $buttons=@($root.FindAll('Descendants',(Property-Is $ae::AutomationIdProperty 'SystemTrayIcon')) |
                        Where-Object { !$_.Current.IsOffscreen -and $_.Current.Name -in 'Show Hidden Icons','显示隐藏的图标','显示隐藏图标' })
                    if ($buttons.Count -eq 1) {
                        $invoke=$null
                        if ($buttons[0].TryGetCurrentPattern([Windows.Automation.InvokePattern]::Pattern,[ref]$invoke)) {
                            Assert-WechatKeyboardIdle
                            $invoke.Invoke(); $expanded=$true
                        }
                    }
                }
            }
        } catch [Windows.Automation.ElementNotAvailableException] {}
        Start-Sleep -Milliseconds 200
    }
    return $false
}

function Open-ClassicWechatTray($candidates) {
    $shell=Get-ShellTrayRoot 'Shell_TrayWnd'
    if (!$shell) { return $false }
    $tray=[IntPtr]$shell.Current.NativeWindowHandle
    $explorer=$shell.Current.ProcessId
    for ($attempt=0; $attempt -lt 9; $attempt++) {
        if ($attempt) { Start-Sleep -Milliseconds 100 }
        $titles=@()
        foreach ($candidate in $candidates) {
            $handle=Resolve-Grant $candidate
            if (!$handle -or [WxWindow]::IsWindowVisible($handle)) { return $false }
            if ($candidates.Count -gt 1 -and ($candidate.pid -ne $candidates[0].pid -or
                $candidate.started -ne $candidates[0].started -or
                [WxWindow]::ClassName($handle) -notmatch '^Qt[0-9]+QWindowIcon$')) { return $false }
            $title=[WxWindow]::WindowText($handle).Trim()
            if ($title -notin '微信','WeChat','Weixin' -or $title -in $titles) { return $false }
            $titles+=$title
        }
        Assert-WechatKeyboardIdle
        $action=[WxWindow]::InvokeClassicWechat($tray,$explorer,($attempt -eq 0),$titles)
        if ($action -eq 1) { return $true }
        if (!$attempt -and $action -ne 2) { return $false }
    }
    return $false
}
function Restore-TrayCandidate {
    $candidates=@(foreach ($proc in @(Get-WechatWindowProcesses $false)) {
        if (!(Is-Official $proc)) { continue }
        foreach ($handle in [WxWindow]::MainHandles($proc.Id,$false)) {
            $className=[WxWindow]::ClassName($handle)
            if ($className -in 'WeChatMainWndForPC','mmui::MainWindow' -or $className -match '^Qt[0-9]+QWindowIcon$') {
                Get-Identity $proc $handle
            }
        }
    })
    if (!$candidates.Count) { return $false }
    if ([Environment]::OSVersion.Version.Build -lt 22000) {
        try {
            if (Open-ClassicWechatTray $candidates) { return $true }
        } catch { return $false }
    }
    if ($candidates.Count -ne 1) { return $false }
    return Open-WechatTrayWindow $candidates[0]
}
function Select-Grant($persona, $offerSessionSend, $offerChatRead, $offerTargetDraft) {
    $form = New-Object Windows.Forms.Form -Property @{
        Text='Keepwork · 连接本机微信窗口'; Width=520; Height=280; StartPosition='CenterScreen'
        TopMost=$true; ShowInTaskbar=$true; MaximizeBox=$false; MinimizeBox=$false; FormBorderStyle='FixedDialog'
    }
    $timer = New-Object Windows.Forms.Timer -Property @{Interval=110000}
    $scanTimer = New-Object Windows.Forms.Timer -Property @{Interval=100}
    $selection = @{choices=@(); failure=$null; shown=$false; wakeUntil=[DateTime]::MinValue}
    try {
        $label = New-Object Windows.Forms.Label -Property @{Left=18;Top=18;Width=469;Height=88;UseMnemonic=$false}
        $label.Text = '正在查找本机微信窗口并验证应用签名…'
        $box = New-Object Windows.Forms.ComboBox -Property @{Left=20;Top=108;Width=457;DropDownStyle='DropDownList'}
        $allow = New-Object Windows.Forms.Button -Property @{Left=258;Top=164;Width=105;Height=34;Text='同意读取';DialogResult='OK';Enabled=$false}
        $cancel = New-Object Windows.Forms.Button -Property @{Left=372;Top=164;Width=105;Height=34;Text='取消';DialogResult='Cancel'}
        $box.add_SelectedIndexChanged({$allow.Enabled = $box.SelectedIndex -ge 0})
        $form.Controls.AddRange(@($label,$box,$allow,$cancel))
        if ([object]::Equals($offerSessionSend,$true)) {
            $form.Height=345; $allow.Top=226; $cancel.Top=226
            $sendOption=New-Object Windows.Forms.CheckBox -Property @{
                Name='AllowSessionSend';Left=20;Top=146;Width=457;Height=26
                Text='本次连接免逐条确认';Checked=$true;UseMnemonic=$false
            }
            $details=New-Object Windows.Forms.Label -Property @{
                Left=40;Top=175;Width=437;Height=45;UseMnemonic=$false
                Text='勾选后，分身可按你输入的收件人和正文直接发微信消息。断开连接、微信窗口关闭或助手重启后失效。'
            }
            $allow.Text='授权读取和发送'
            $sendOption.add_CheckedChanged({
                $allow.Text=if ($sendOption.Checked) { '授权读取和发送' } else { '同意读取' }
            })
            $form.Controls.AddRange(@($sendOption,$details))
        }
        if ([object]::Equals($offerChatRead,$true)) {
            $top=$allow.Top
            $chatOption=New-Object Windows.Forms.CheckBox -Property @{
                Name='AllowChatRead';Left=20;Top=$top;Width=457;Height=25
                Text='允许读取指定会话的可见消息';Checked=$true;UseMnemonic=$false
            }
            $chatDetails=New-Object Windows.Forms.Label -Property @{
                Left=40;Top=($top+26);Width=437;Height=42;UseMnemonic=$false
                Text='你指定会话后，助手可打开该会话，将窗口中可见的文字消息交给当前分身模型处理。此授权随本次窗口连接失效。'
            }
            $form.Height+=76; $allow.Top+=76; $cancel.Top+=76
            $form.Controls.AddRange(@($chatOption,$chatDetails))
            if ([object]::Equals($request.offerHistory,$true)) {
                $historyOption=New-Object Windows.Forms.CheckBox -Property @{
                    Name='AllowHistory';Left=20;Top=$allow.Top;Width=457;Height=26
                    Text='同步最近 100 条消息（打开指定会话时自动滚动，不限日期）';Checked=$true;UseMnemonic=$false
                }
                $chatOption.add_CheckedChanged({$historyOption.Enabled=$chatOption.Checked})
                $form.Height+=34; $allow.Top+=34; $cancel.Top+=34
                $form.Controls.Add($historyOption)
            }
            if ([object]::Equals($request.offerImagePreview,$true)) {
                $imageOption=New-Object Windows.Forms.CheckBox -Property @{
                    Name='AllowImagePreview';Left=20;Top=$allow.Top;Width=457;Height=26
                    Text='同步可见图片缩略图（仅在本机显示，不交给分身）';Checked=$true;UseMnemonic=$false
                }
                $chatOption.add_CheckedChanged({$imageOption.Enabled=$chatOption.Checked})
                $form.Height+=34; $allow.Top+=34; $cancel.Top+=34
                $form.Controls.Add($imageOption)
            }
        }
        if ([object]::Equals($offerTargetDraft,$true)) {
            $top=$allow.Top
            $targetOption=New-Object Windows.Forms.CheckBox -Property @{
                Name='AllowTargetDraft';Left=20;Top=$top;Width=457;Height=25
                Text='允许自动切换会话并填入草稿（由我手动发送）';Checked=$false;UseMnemonic=$false
            }
            $targetDetails=New-Object Windows.Forms.Label -Property @{
                Left=40;Top=($top+26);Width=437;Height=48;UseMnemonic=$false
                Text='本次连接可核对首屏头像、聊天标题和空输入框。打开聊天可能清除未读，填入会替换剪贴板。请在微信中核对后发送。'
            }
            $form.Height+=80; $allow.Top+=80; $cancel.Top+=80
            $form.Controls.AddRange(@($targetOption,$targetDetails))
            # A request for assisted drafting must not opt the user into sending.
            if ($sendOption) { $sendOption.Checked=$false }
            $updateLabel={
                $allow.Text=if ($sendOption -and $sendOption.Checked) { '授权读取和发送' }
                    elseif ($targetOption.Checked) { '授权读取和填入' } else { '同意读取' }
            }
            $targetOption.add_CheckedChanged($updateLabel)
            if ($sendOption) { $sendOption.add_CheckedChanged($updateLabel) }
        }
        $form.CancelButton=$cancel; $form.AcceptButton=$cancel
        $scanTimer.add_Tick({
            $scanTimer.Stop()
            try {
                # windowsHide can apply SW_HIDE to the first top-level window despite ShowDialog.
                # Explicitly show this HWND once the modal message loop has started.
                if (!$selection.shown) {
                    $handle = $form.Handle
                    [void][WxWindow]::ShowWindow($handle,5)
                    if (![WxWindow]::IsWindowVisible($handle)) { [void][WxWindow]::ShowWindow($handle,5) }
                    if (![WxWindow]::IsWindowVisible($handle)) { throw 'hidden' }
                    $form.Activate()
                    if (![WxWindow]::SetForegroundWindow($handle)) { [void][WxWindow]::FlashWindow($handle,$true) }
                    $form.Refresh()
                    $selection.shown=$true
                }
                $selection.choices = @(Get-Candidates)
                if (!$selection.choices.Count) {
                    if ($selection.wakeUntil -eq [DateTime]::MinValue) {
                        # A failed wake must not toggle the overflow on every scan.
                        $selection.wakeUntil=[DateTime]::UtcNow
                        if (Restore-TrayCandidate) { $selection.wakeUntil=[DateTime]::UtcNow.AddSeconds(6) }
                    }
                    $label.Text = if ([DateTime]::UtcNow -lt $selection.wakeUntil) {
                        '正在唤醒托盘中的微信，找到后会自动选中唯一窗口。'
                    } else {
                        '正在等待微信主窗口。请双击任务栏右下角的微信图标，打开聊天列表。如果图标已折叠，请先点「显示隐藏的图标」箭头。窗口出现后会自动刷新。'
                    }
                    $scanTimer.Interval=1500
                    $scanTimer.Start()
                    return
                }
                foreach ($choice in $selection.choices) {
                    [void]$box.Items.Add(('微信  ·  进程 {0}  ·  窗口 {1}' -f $choice.pid,$choice.hwnd))
                }
                if ($selection.choices.Count -eq 1) { $box.SelectedIndex=0 }
                $label.Text = '分身「' + $persona + '」申请在连接或手动检查时读取所选微信主窗口中可见的会话名称、摘要和时间。点击同步全部会话或定位会话时会滚动列表。无障碍控件不可用时，会在本机识别列表图片。最小化的窗口会还原。断开连接、微信窗口关闭或助手重启后授权失效。请选择要授权的窗口。'
            } catch {
                $selection.failure = $_.Exception.Message
                $form.Close()
            }
        })
        $timer.add_Tick({$form.Tag='timeout'; $form.Close()})
        $scanTimer.Start(); $timer.Start()
        $response = $form.ShowDialog()
        if ($selection.failure) { throw $selection.failure }
        if ($form.Tag -eq 'timeout') {
            if (!$selection.choices.Count) { throw 'no-window' }
            throw 'timeout'
        }
        if ($response -ne 'OK' -or $box.SelectedIndex -lt 0) { throw 'denied' }
        $grant = $selection.choices[$box.SelectedIndex]
        if (!(Resolve-Grant $grant)) { throw 'gone' }
        if ([object]::Equals($offerSessionSend,$true)) {
            $grant.sendMode=if ($sendOption.Checked) { 'session' } else { 'confirm' }
        }
        if ([object]::Equals($offerChatRead,$true) -and $chatOption.Checked) {
            $grant.chatReadVersion=1
            if ($historyOption -and $historyOption.Checked) { $grant.history=$true }
            if ($imageOption -and $imageOption.Checked) { $grant.imagePreview=$true }
        }
        if ([object]::Equals($offerTargetDraft,$true) -and $targetOption.Checked) { $grant.targetDraftVersion=1 }
        return $grant
    } finally { $scanTimer.Dispose(); $timer.Dispose(); $form.Dispose() }
}
function Property-Is($property, $value) {
    return [Windows.Automation.PropertyCondition]::new($property,$value)
}
function Find-SessionList($root) {
    $ae = [Windows.Automation.AutomationElement]
    foreach ($id in 'session_list','SessionList','SessionListView') {
        $list = $root.FindFirst('Descendants',(Property-Is $ae::AutomationIdProperty $id))
        if ($list -and !$list.Current.IsOffscreen) { return $list }
    }
    foreach ($className in 'mmui::ChatSessionList','mmui::SessionListView') {
        $list = $root.FindFirst('Descendants',(Property-Is $ae::ClassNameProperty $className))
        if ($list -and !$list.Current.IsOffscreen) { return $list }
    }
    foreach ($name in '会话','会话列表','聊天','Chats','Conversations') {
        $condition = [Windows.Automation.AndCondition]::new(
            (Property-Is $ae::ControlTypeProperty ([Windows.Automation.ControlType]::List)),
            (Property-Is $ae::NameProperty $name))
        $list = $root.FindFirst('Descendants',$condition)
        if ($list -and !$list.Current.IsOffscreen) { return $list }
    }
}
function Read-Row($item) {
    # The row's accessible label belongs to the session list, never to the chat transcript.
    $name=''; $preview=''; $time=''; $pinned=$false
    foreach ($line in ([string]$item.Current.Name -split '\r?\n')) {
        $line=$line.Trim()
        if (!$line) { continue }
        if ($line -match '^(?:置顶(?:聊天)?|Pinned(?: chat)?)$') { $pinned=$true; continue }
        if (!$name) { $name=$line; continue }
        if (!$time -and $line -match '^(?:\d{1,2}:\d{2}|昨天|前天|星期[一二三四五六日天]|周[一二三四五六日天]|\d{1,4}[-/.月]\d{1,2}(?:[-/.]\d{1,2}|日)?)(?:\s+\d{1,2}:\d{2})?$') {
            $time=$line; continue
        }
        if (!$preview) { $preview=$line }
    }
    if (!$name) { return }
    return @{name=$name.Substring(0,[Math]::Min(200,$name.Length));preview=$preview.Substring(0,[Math]::Min(500,$preview.Length));time=$time;pinned=$pinned}
}
function Convert-SessionWords($words,$anchors=$null) {
    $slots=@{}
    foreach ($word in $words) {
        $rect=$word.BoundingRect
        $y=($rect.Y+$rect.Height/2)/3
        $row=[int][Math]::Floor($y/65)
        if ($row -lt 0 -or $row -ge 5) { continue }
        $slot=2*$row+[int](($y%65) -ge 33)
        $slots[$slot]+= @($word)
    }
    for ($i=0;$i -lt 10;$i+=2) {
        if (!$slots[$i]) { continue }
        $parts=foreach ($slot in $i,($i+1)) {
            $line=''; $right=0
            foreach ($word in ($slots[$slot] | Sort-Object {$_.BoundingRect.X})) {
                if (!$word) { continue }
                $rect=$word.BoundingRect
                if ($line -and $rect.X-$right -gt 12) { $line+=' ' }
                $line+=$word.Text
                $right=$rect.X+$rect.Width
            }
            $line.Trim()
        }
        $name=$parts[0]; $time=''
        if ($name -match '^(.+?)\s+(\d{1,2}[:：]\d{2}|昨天|前天|星期[一二三四五六日天]|周[一二三四五六日天])$') {
            $name=$Matches[1]; $time=$Matches[2]
        }
        if (!$name -or $name.Length -gt 200 -or $parts[1].Length -gt 500) { continue }
        $record=@{name=$name;preview=$parts[1];time=$time;pinned=$false}
        if ($anchors -and $anchors[$i/2]) { $record.draftAnchor=$anchors[$i/2] }
        $record
    }
}
function Read-VisualWords($image,$chat=$false) {
    if (!$image) { return }
    $width=$image.Width; $height=$image.Height
    $pixels=[WxWindow]::Pixels($image,$chat)
    Add-Type -AssemblyName System.Runtime.WindowsRuntime
    $null=[Windows.Media.Ocr.OcrEngine,Windows.Foundation,ContentType=WindowsRuntime]
    $null=[Windows.Graphics.Imaging.SoftwareBitmap,Windows.Foundation,ContentType=WindowsRuntime]
    $language=[Windows.Media.Ocr.OcrEngine]::AvailableRecognizerLanguages | Where-Object { $_.LanguageTag -like 'zh*' } | Select-Object -First 1
    if (!$language) { throw 'missing-ocr' }
    $engine=[Windows.Media.Ocr.OcrEngine]::TryCreateFromLanguage($language)
    $buffer=[System.Runtime.InteropServices.WindowsRuntime.WindowsRuntimeBufferExtensions]::AsBuffer($pixels)
    $bitmap=[Windows.Graphics.Imaging.SoftwareBitmap]::CreateCopyFromBuffer($buffer,[Windows.Graphics.Imaging.BitmapPixelFormat]::Bgra8,$width,$height)
    try {
        $asTask=[System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object {
            $_.Name -eq 'AsTask' -and $_.IsGenericMethod -and $_.GetParameters().Count -eq 1 -and $_.GetParameters()[0].ParameterType.Name -like 'IAsyncOperation?1'
        } | Select-Object -First 1
        $task=$asTask.MakeGenericMethod([Windows.Media.Ocr.OcrResult]).Invoke($null,@($engine.RecognizeAsync($bitmap)))
        if (!$task.Wait(4000)) { return }
        if ($chat) { $task.Result.Lines | ForEach-Object { $_.Text } }
        else { $task.Result.Lines | ForEach-Object { $_.Words } }
    } finally { $bitmap.Dispose() }
}
function Read-VisualSessions($grant,$handle) {
    if ((Resolve-Grant $grant) -ne $handle) { return }
    $anchors=if ($grant.targetDraftVersion -eq 1) { ,([string[]]::new(5)) }
    $image=[WxWindow]::PreviewStrip($handle,$grant.pid,$anchors)
    try { $rows=@(Convert-SessionWords @(Read-VisualWords $image) $anchors) }
    catch {
        if ($_.Exception.Message -eq 'missing-ocr') { return @{status='微信未提供会话控件';notice='请在 Windows 语言设置中安装中文文字识别后重新检查。'} }
        throw
    }
    if (!$rows.Count -or (Resolve-Grant $grant) -ne $handle) { return }
    return @{status='仅可预览会话';rows=$rows;notice='微信未提供无障碍控件。首屏由本机文字识别，可能有误。读取正文、发送和自动回复已停用，恢复无障碍支持后请重新连接。'}
}
function Test-DraftHeading($image,[string]$name,$group=$null) {
    $title=''
    $right=0
    foreach ($word in @(Read-VisualWords $image | Sort-Object {$_.BoundingRect.X})) {
        $rect=$word.BoundingRect
        if ($title -and $rect.X-$right -gt 12) { $title+=' ' }
        $title+=$word.Text
        $right=$rect.X+$rect.Width
    }
    if (!$title -or $title.Contains('…') -or $title.Contains('...')) { return $false }
    $groupTitle=$title -replace '\s*[(（]\s*[0-9]{1,5}\s*[)）]$',''
    if ($group) { $group.Value=$groupTitle -cne $title }
    if ([string]::Equals($title,$name,[StringComparison]::Ordinal)) { return $true }
    return [string]::Equals($groupTitle,$name,[StringComparison]::Ordinal)
}
function Read-VerifiedBubbles($packet,$handle,$initial,$group) {
    $f=[WxWindow]::DraftLayout($handle,$packet.window.pid,$packet.draftAnchor,$false,$true)
    if (!$f.Selected -or !$f.ChatStamp -or $f.Heading -cne $initial.Heading) {throw 'chat-changed'}
    $messages=@()
    try {
        foreach ($item in @($f.Bubbles | Select-Object -Last 20)) {
            $text=''
            if($item.Image) {
                $lines=@(Read-VisualWords $item.Image $true)
                $text=($lines -join [char]10).Trim() -replace '(?<=[\u3400-\u9fff]) +(?=[\u3400-\u9fff])',''
            }
            if(!$text -or $text.Length -gt 2000) {
                $messages+=@{id=$item.Id;direction='unknown';text='[未识别的消息]'}
            } else { $messages+=@{id=$item.Id;direction=$item.Direction;text=$text} }
        }
    } finally { foreach($item in $f.Bubbles){ if($item.Image){ $item.Image.Dispose() } } }
    $check=[WxWindow]::DraftLayout($handle,$packet.window.pid,$packet.draftAnchor,$false)
    if(!$check.Selected -or $check.Heading -cne $f.Heading -or $check.ChatStamp -cne $f.ChatStamp -or
        (Resolve-Grant $packet.window) -ne $handle) {throw 'chat-changed'}
    return @{messages=$messages;stamp=$f.ChatStamp;atTail=$f.AtTail;empty=$check.Empty;group=$group}
}
function Set-TargetDraft($packet) {
    $grant=$packet.window; $name=$packet.recipient; $body=$packet.text
    $reading=$packet.action -ceq 'read-visual-chat'
    $watching=$packet.observeOnly -eq $true -or !!$packet.expectedStamp
    if ($grant.targetDraftVersion -ne 1 -or $packet.background -or $name -isnot [string] -or
        [string]::IsNullOrWhiteSpace($name) -or $name -match '…|\.\.\.|[\r\n]' -or
        ($reading -and !$packet.draftAnchor) -or
        (!$reading -and ($body -isnot [string] -or [string]::IsNullOrWhiteSpace($body) -or $body.Length -gt 12000 -or $body.Contains([char]0)))) { throw 'draft-target' }
    if (!$watching) { Enter-SendWindow $grant $false }
    $handle=Resolve-Grant $grant
    if (!$handle -or [WxWindow]::GetForegroundWindow() -ne $handle) { throw 'draft-target' }
    $serial=[WxWindow]::LastInteraction()
    if ($packet.expectedStamp -and ([Environment]::TickCount -band 4294967295L)-[long]$serial -lt 3000) { throw 'send-review' }
    if (!$packet.draftAnchor) {
        # Native control path. Never call Invoke-WindowChat, which can send.
        Open-SendRecipient $grant $name
        $view=Get-SendView $grant $name
        if ((Get-SendEditorText $view.editor).Length -or (Get-QuotePreview $view)) { throw 'send-draft' }
        if ([WxWindow]::GetForegroundWindow() -ne $handle -or [WxWindow]::LastInteraction() -ne $serial -or
            !(Test-RecipientTitle (Get-SendRoot $grant) $grant.pid $name)) { throw 'draft-target' }
        Set-SendEditorText $view.editor $body
        $fresh=Get-SendView $grant $name
        if (![string]::Equals((Get-SendEditorText $fresh.editor),$body,[StringComparison]::Ordinal)) { throw 'draft-fill' }
        return @{state='filled'}
    }
    $anchor=$packet.draftAnchor
    $fresh=Read-VisualSessions $grant $handle
    $matchesByName=@($fresh.rows | Where-Object { [string]::Equals($_.name,$name,[StringComparison]::Ordinal) })
    if ($matchesByName.Count -ne 1 -or $matchesByName[0].draftAnchor -cne $anchor) { throw 'draft-target' }
    $frame=[WxWindow]::DraftLayout($handle,$grant.pid,$anchor,$false)
    if (!$frame) { throw 'draft-target' }
    if (!$frame.Selected) {
        if($watching){throw 'chat-changed'}
        if (![WxWindow]::FocusDraft($handle,$grant.pid,$serial,90,$frame.RowY)) { throw 'draft-target' }
        Start-Sleep -Milliseconds 350
    }
    $frame=[WxWindow]::DraftLayout($handle,$grant.pid,$anchor,$true)
    $group=$false
    if (!$frame -or !$frame.Selected -or !(Test-DraftHeading $frame.Title $name ([ref]$group))) { throw 'draft-target' }
    if ($reading) { return Read-VerifiedBubbles $packet $handle $frame $group }
    if ($packet.expectedStamp -and (!$frame.Empty -or $frame.ChatStamp -cne $packet.expectedStamp)) { throw 'send-review' }
    if ($packet.action -ceq 'submit-target-text' -and $frame.SendReady) {
        return @{state='existing';serial=$serial;heading=$frame.Heading}
    }
    if (!$frame.Empty) { throw 'draft-busy' }
    $check=[WxWindow]::DraftLayout($handle,$grant.pid,$anchor,$false)
    if (!$check.Selected -or !$check.Empty -or $check.Heading -cne $frame.Heading -or
        ($packet.expectedStamp -and $check.ChatStamp -cne $packet.expectedStamp) -or
        $check.EditorX -ne $frame.EditorX -or $check.EditorY -ne $frame.EditorY -or
        (Resolve-Grant $grant) -ne $handle -or
        ![WxWindow]::FocusDraft($handle,$grant.pid,$serial,$frame.EditorX,$frame.EditorY)) { throw 'draft-target' }
    Start-Sleep -Milliseconds 100
    if (![WxWindow]::PasteDraft($handle,$grant.pid,$serial,$body,$anchor,$frame)) { throw 'draft-fill' }
    return @{state='paste-requested';heading=$frame.Heading;serial=[WxWindow]::LastInteraction()}
}
# Only a one-use desktop send click can enter this path. No automatic retry.
function Submit-TargetText($packet) {
    $grant=$packet.window; $anchor=$packet.draftAnchor
    if ($packet.action -cne 'submit-target-text' -or !$anchor -or $packet.background) { throw 'draft-target' }
    $handle=Resolve-Grant $grant
    $prepared=Set-TargetDraft $packet
    if ($prepared.state -eq 'paste-requested') { Start-Sleep -Milliseconds 200 }
    $frame=[WxWindow]::DraftLayout($handle,$grant.pid,$anchor,$true)
    if (!$frame.Selected -or !$frame.SendReady -or $frame.Heading -cne $prepared.heading -or
        ($packet.expectedStamp -and $frame.ChatStamp -cne $packet.expectedStamp) -or
        !(Test-DraftHeading $frame.Title $packet.recipient) -or (Resolve-Grant $grant) -ne $handle) { throw 'send-review' }
    if (![WxWindow]::ReadBackDraft($handle,$grant.pid,$prepared.serial,$packet.text,$anchor,$frame)) { throw 'send-draft' }
    if ((Resolve-Grant $grant) -ne $handle) { throw 'send-review' }
    $clicked=[WxWindow]::ClickDraftSend($handle,$grant.pid,$frame.VerifiedAt,$anchor,$frame)
    if ($clicked -lt 0) { throw 'send-hit' }
    if ($clicked -eq 1) {
        for ($i=0;$i -lt 6;$i++) {
            Start-Sleep -Milliseconds 160
            $receipt=[WxWindow]::DraftLayout($handle,$grant.pid,$anchor,$false)
            if (!$receipt.Selected -or $receipt.Heading -cne $frame.Heading) { break }
            if ($receipt.Empty) { return @{state='submitted'} }
        }
    }
    return @{state='unknown'}
}
function Get-WxRowKey($item) {
    $runtime=$item.GetRuntimeId() -join '.'
    if (!$runtime) { throw 'chat-list' }
    # Qt reassigns a physical cell to the next conversation as it scrolls.
    # Keep the runtime ID for targeting, and bind it to the provider's item ID.
    $id=[string]$item.Current.AutomationId
    if ($item.Current.ClassName -ne 'mmui::ChatSessionCell' -or $id -cnotmatch '^session_item_.+') { return $runtime }
    $digest=[Security.Cryptography.SHA256]::Create()
    try {
        return $runtime+'#'+[BitConverter]::ToString($digest.ComputeHash([Text.Encoding]::UTF8.GetBytes($id))).Replace('-','')
    } finally { $digest.Dispose() }
}
# Directory scans are always explicit. Qt's XTableView often has no ScrollPattern.
# Send wheel messages to the granted HWND at the list bounds, never to the desktop.
function Get-WxPage($grant) {
    $handle=Resolve-Grant $grant
    if (!$handle) { throw 'gone' }
    if (![WxWindow]::IsWindowVisible($handle) -or [WxWindow]::IsIconic($handle)) { throw 'chat-foreground' }
    $root=[Windows.Automation.AutomationElement]::FromHandle($handle)
    $list=Find-SessionList $root
    if (!$list -or $list.Current.ProcessId -ne $grant.pid) { throw 'chat-list' }
    $area=$list.Current.BoundingRectangle
    if ($area.IsEmpty -or $area.Height -lt 36 -or $area.Width -lt 32) { throw 'chat-list' }
    $rows=@()
    foreach ($item in $list.FindAll('Children',[Windows.Automation.Condition]::TrueCondition)) {
        $current=$item.Current
        if ($current.ProcessId -ne $grant.pid -or $current.IsOffscreen -or
            ($current.ControlType -ne [Windows.Automation.ControlType]::ListItem -and
            $current.ClassName -notin 'mmui::ChatSessionCell','mmui::ChatSessionItem','mmui::ChatSessionItemView')) { continue }
        $rect=$current.BoundingRectangle
        if ($rect.IsEmpty -or $rect.Height -lt 1 -or !$area.IntersectsWith($rect) -or
            $rect.Top -ge $area.Bottom -or $rect.Bottom -le $area.Top) { continue }
        $row=Read-Row $item
        if (!$row) { continue }
        $row.key=Get-WxRowKey $item
        $row.top=[int]($rect.Top-$area.Top)
        $row.cut=$rect.Top -lt ($area.Top-1) -or $rect.Bottom -gt ($area.Bottom+1)
        $rows+=$row
    }
    # Windows PowerShell 5.1 does not sort a hashtable by a named property.
    $rows=@($rows | Sort-Object { $_.top })
    if (!$rows.Count -or !(Resolve-Grant $grant)) { throw 'chat-list' }
    $scroll=$null
    $percent=-1
    if ($list.TryGetCurrentPattern([Windows.Automation.ScrollPattern]::Pattern,[ref]$scroll)) { $percent=$scroll.Current.VerticalScrollPercent }
    # A restored Qt viewport can have entirely new runtime IDs. Compare the
    # ordered provider IDs, labels and coordinates for position checks only.
    $mark=($rows | ForEach-Object { ($_.key -split '#')[-1]+':'+$_.top+':'+$_.name.Length+':'+$_.name }) -join '|'
    $wheel=1
    if ($list.Current.ClassName -eq 'mmui::XTableView') {
        $wheel=[Math]::Max(1,[Math]::Min(4,[int][Math]::Floor($area.Height/125)))
    }
    return @{rows=$rows;mark=$mark;handle=$handle;area=$area;scroll=$scroll;percent=$percent;wheel=$wheel}
}
function Move-WxPage($grant,$page,[int]$direction,$guard,[int]$units=0) {
    if ([DateTime]::UtcNow -ge $guard.until) { throw 'scan-timeout' }
    if ([WxWindow]::UserChanged($guard.input,$guard.backgroundList)) { throw 'scan-user' }
    if ((Resolve-Grant $grant) -ne $page.handle) { throw 'gone' }
    if ($page.scroll -and $page.percent -ge 0) {
        $step=[Math]::Max(0.5,$page.scroll.Current.VerticalViewSize * 0.58)
        $next=[Math]::Max(0.0,[Math]::Min(100.0,($page.percent+$direction*$step)))
        $page.scroll.SetScrollPercent(-1,$next)
    } else {
        $area=$page.area
        if (!$units) { $units=120*$page.wheel }
        if (![WxWindow]::WheelList($page.handle,[int]($area.Left+$area.Width*0.5),[int]($area.Top+$area.Height*0.5),($direction*$units))) { throw 'scan-scroll' }
    }
    # Qt is still animating and recycling cells at 110 ms on Windows.
    Start-Sleep -Milliseconds 220
    $nextPage=Get-WxPage $grant
    if ($nextPage.mark -ceq $page.mark) {
        Start-Sleep -Milliseconds 110
        $nextPage=Get-WxPage $grant
    }
    if ([WxWindow]::UserChanged($guard.input,$guard.backgroundList)) { throw 'scan-user' }
    if ($page.wheel -gt 1 -and $units -eq 120*$page.wheel) {
        $pos=[Array]::IndexOf(@($page.rows.key),$nextPage.rows[0].key)
        if ($pos -ge 0) {
            $pixels=[Math]::Abs($page.rows[$pos].top-$nextPage.rows[0].top)
            if ($pixels -gt $guard.stride) { $guard.stride=$pixels }
        }
    }
    return $nextPage
}
function Get-WxPageOffset($upper,$lower) {
    $offset=[Array]::IndexOf(@($upper.rows.key),$lower.rows[0].key)
    if ($offset -lt 0) { throw 'scan-order' }
    for ($i=0;$i -lt $lower.rows.Count -and $i+$offset -lt $upper.rows.Count;$i++) {
        $a=$upper.rows[$offset+$i];$b=$lower.rows[$i]
        if ($a.key -cne $b.key -or $a.name -cne $b.name) { throw 'scan-order' }
    }
    return $offset
}
function Get-WxRestoreDistance($page,$saved) {
    # At either edge the wheel can move less than a full step. Estimate the
    # residual distance only from unambiguous rows in the two viewports.
    $distance=$null
    $anchors=0
    foreach ($row in $saved.rows) {
        $key=($row.key -split '#')[-1]
        $matches=@($page.rows | Where-Object { ($_.key -split '#')[-1] -ceq $key -and $_.name -ceq $row.name })
        if ($matches.Count -ne 1) { continue }
        $shift=$matches[0].top-$row.top
        if ($null -ne $distance -and $shift -ne $distance) { return }
        $distance=$shift
        $anchors++
    }
    # One name-derived Qt provider ID may also occur far down the list.
    if ($anchors -ge 2) { return $distance }
}
function Find-WxTargetRow($rows,$target) {
    $index=-1
    for ($i=0;$i -lt $rows.Count;$i++) {
        if (![string]::Equals($rows[$i].name,$target.name,[StringComparison]::Ordinal)) { continue }
        if ($index -ge 0) { throw 'chat-ambiguous' }
        $index=$i
    }
    if ($index -lt 0 -or $rows[$index].cut) { return }
    $row=$rows[$index]
    if ($row.key -ceq $target.key) { return $row }
    # Only an explicit read may re-resolve a recycled Qt cell. The helper
    # supplies the ordered keys from the trusted directory, never the caller.
    $context=$target.context
    if ($context.Count -ne 5 -or $context[2] -cne $target.key -or $target.key -cnotmatch '#[A-F0-9]{64}$') { return }
    $neighbors=@{}
    for ($offset=-2;$offset -le 2;$offset++) {
        $pos=$index+$offset
        if ($pos -lt 0 -or $pos -ge $rows.Count) { continue }
        $expected=$context[$offset+2]
        if ($expected -cnotmatch '#[A-F0-9]{64}$') { return }
        $provider=$expected.Split('#')[-1]
        if (!$rows[$pos].key.EndsWith('#'+$provider,[StringComparison]::Ordinal)) { return }
        if ($offset -ne 0 -and $provider -cne $target.key.Split('#')[-1]) { $neighbors[$provider]=$true }
    }
    if ($neighbors.Count -ge 2) { return $row }
}
function Read-WxDirectory($grant,$target) {
    $guard=@{until=[DateTime]::UtcNow.AddSeconds(80);input=[WxWindow]::InputTick();backgroundList=[IntPtr]::Zero}
    $saved=Get-WxPage $grant
    if ((!$target -or $target.read) -and [WxWindow]::GetForegroundWindow() -ne $saved.handle) { $guard.backgroundList=$saved.handle }
    $page=$saved
    $result=@{rows=@();complete=$false;restored=$false}
    # Keep the verified run back to the starting viewport. The downward pass
    # starts at the same top, but Qt can allocate fresh cells on the way back.
    $climb=@($saved.rows)
    $seen=@{}
    $moved=$false
    $found=$false
    $steps=0
    $at=0
    try {
        # Establish the top without opening a chat. A blocked wheel alone cannot prove completeness.
        for ($edge=0;$edge -lt 2;) {
            if ($page.percent -eq 0) { break }
            $next=Move-WxPage $grant $page -1 $guard
            if ($next.mark -ceq $page.mark) { $edge++;continue }
            $edge=0;$steps++;$moved=$true
            $previous=$page;$page=$next
            $offset=Get-WxPageOffset $page $previous
            if ($offset -gt 0) { $climb=$page.rows[0..($offset-1)]+$climb }
            if ($climb.Count -gt 3000) { throw 'scan-limit' }
        }
        if ($page.percent -gt 0 -or $page.rows[0].top -lt -1) { throw 'scan-top' }
        $edge=0
        while ($true) {
            # A clipped row can become clickable on the next overlapping page.
            # Check before de-duplication so the second sighting is considered.
            if ($target) {
                $candidate=Find-WxTargetRow $page.rows $target
                if ($candidate) { $found=$true; return $candidate }
            }
            foreach ($row in $page.rows) {
                $key=$row.key
                if (!$key) { throw 'scan-scroll' }
                if ($seen.ContainsKey($key)) {
                    if ($seen[$key] -cne $row.name) { throw 'scan-order' }
                    continue
                }
                $seen[$key]=$row.name
                $result.rows+=$row
            }
            if ($result.rows.Count -gt 3000) { throw 'scan-limit' }
            if ($page.percent -ge 99.999) { $result.complete=$true; break }
            $next=Move-WxPage $grant $page 1 $guard
            if ($next.mark -ceq $page.mark) {
                $edge++
                if ($edge -lt 3) { continue }
                if (!$moved -or $page.percent -ge 0 -or $page.rows[-1].cut) { throw 'scan-scroll' }
                $result.complete=$true;break
            }
            $edge=0;$moved=$true;$at++
            $previous=$page;$page=$next
            # Require an ordered overlap. A jump or a reused row id cannot prove full coverage.
            $offset=Get-WxPageOffset $previous $page
            for ($i=$previous.rows.Count-$offset;$i -lt $page.rows.Count;$i++) {
                if ($seen.ContainsKey($page.rows[$i].key)) { throw 'scan-order' }
            }
        }
        if ($result.rows.Count -lt $climb.Count) { throw 'scan-order' }
    } catch {
        if ($_.Exception.Message -eq 'gone') { throw }
        if ($target.read -and $_.Exception.Message -in 'scan-user','scan-order','scan-timeout','chat-ambiguous') { throw }
        $result.complete=$false
        if ($climb.Count -gt $result.rows.Count) { $result.rows=$climb }
        $result.notice=switch ($_.Exception.Message) {
            'scan-user' { '检测到键鼠操作，已停止滚动。请重试，同步期间暂停操作微信。' }
            'scan-order' { '会话顺序变化或滚动跳行，未能连续读取。请重试。' }
            'scan-top' { '未能回到列表顶部。请在微信中滚到顶部后重试。' }
            'scan-scroll' { '无法继续滚动，请检查微信会话列表后重试。' }
            'scan-timeout' { '同步超时，请重试。' }
            'scan-limit' { '已达到本次同步的会话数量上限。' }
            default { '微信列表暂时不可读取，请打开聊天页后重试。' }
        }
    } finally {
        if (!$found -and ![WxWindow]::UserChanged($guard.input,$guard.backgroundList)) {
            try {
                $guard.until=[DateTime]::UtcNow.AddSeconds(35)
                if ($saved.percent -ge 0) {
                    if ((Resolve-Grant $grant) -eq $saved.handle) { $saved.scroll.SetScrollPercent(-1,$saved.percent); Start-Sleep -Milliseconds 140 }
                } else {
                    $delta=$steps-$at
                    $direction=[Math]::Sign($delta)
                    for ($i=0; $i -lt [Math]::Abs($delta)+3 -and $page.mark -cne $saved.mark; $i++) {
                        # Never keep scrolling past an unreachable starting position.
                        $distance=Get-WxRestoreDistance $page $saved
                        $units=0
                        if ($null -ne $distance) {
                            $toward=[Math]::Sign($distance)
                            if ($direction -and $toward -ne $direction) { break }
                            $direction=$toward
                            if ($guard.stride -gt 0 -and [Math]::Abs($distance) -lt $guard.stride) {
                                $units=[Math]::Max(1,[int]([Math]::Abs($distance)*120*$page.wheel/$guard.stride))
                            }
                        }
                        if (!$direction) { break }
                        $next=Move-WxPage $grant $page $direction $guard $units
                        if ($next.mark -ceq $page.mark) { break }
                        $page=$next
                    }
                }
                $final=Get-WxPage $grant
                $result.restored=$final.mark -ceq $saved.mark
                # Rebind only the exact restored viewport, never by title alone.
                if ($result.restored -and $result.rows.Count -ge $climb.Count) {
                    $first=$climb.Count-$saved.rows.Count
                    for ($i=0;$i -lt $final.rows.Count;$i++) {
                        $row=$result.rows[$first+$i]; $fresh=$final.rows[$i]
                        if ($row.name -cne $fresh.name -or ($row.key -split '#')[-1] -cne ($fresh.key -split '#')[-1]) {
                            $result.restored=$false; break
                        }
                    }
                    if ($result.restored) {
                        for ($i=0;$i -lt $final.rows.Count;$i++) { $result.rows[$first+$i]=$final.rows[$i] }
                    }
                }
            } catch { $result.restored=$false }
        }
    }
    if ($target.read) { throw 'chat-row-changed' }
    if ($target) { throw 'chat-target' }
    if (!$result.restored) {
        $result.complete=$false
        $result.notice=([string]$result.notice+' 未能确认已恢复原列表位置。').Trim()
    }
    if (!$result.complete) { $result.notice='本次读取 '+$result.rows.Count+' 个会话，同步未完成。'+$result.notice }
    if (!(Resolve-Grant $grant)) { throw 'gone' }
    return $result
}
function Assert-WxSelected($packet) {
    $grant=$packet.window
    $root=Get-SendRoot $grant
    if (!(Test-RecipientTitle $root $grant.pid $packet.recipient)) { throw 'chat-target' }
    $sessions=Find-SessionList $root
    if (!$sessions -or $sessions.Current.ProcessId -ne $grant.pid) { throw 'chat-target' }
    $matches=0
    foreach ($row in $sessions.FindAll('Children',[Windows.Automation.Condition]::TrueCondition)) {
        if ((Get-WxRowKey $row) -cne $packet.rowKey) { continue }
        $selection=$null
        if ($row.Current.ProcessId -ne $grant.pid -or $row.Current.IsOffscreen -or
            (Read-Row $row).name -cne $packet.recipient -or
            !$row.TryGetCurrentPattern([Windows.Automation.SelectionItemPattern]::Pattern,[ref]$selection) -or
            !$selection.Current.IsSelected) { throw 'chat-target' }
        $matches++
    }
    if ($matches -ne 1) { throw 'chat-target' }
}
function Assert-WxTarget($packet,[bool]$locate) {
    if (!$packet.rowKey) { return }
    $grant=$packet.window
    $rows=(Get-WxPage $grant).rows
    $target=@{name=$packet.recipient;key=$packet.rowKey;read=($packet.action -ceq 'read-chat')}
    if ($target.read -and $locate) { $target.context=$packet.rowContext }
    $match=Find-WxTargetRow $rows $target
    if (!$match -and $locate -and !@($rows | Where-Object { $_.name -ceq $target.name -and !$_.cut }).Count) {
        $located=Read-WxDirectory $grant $target
        $rows=(Get-WxPage $grant).rows
        $match=Find-WxTargetRow $rows $target
        if ($match -and $match.key -cne $located.key) { throw 'chat-target' }
    }
    if (!$match) {
        if ($target.context) { throw 'chat-row-changed' }
        throw 'chat-target'
    }
    # Pin this request to the current physical cell for the click, selection,
    # title and final transcript checks. Never update the grant or the caller.
    $packet.rowKey=$match.key
}
function Restore-WxReadWindow($grant,$handle,[bool]$requireList) {
    if ([WxWindow]::IsWindowVisible($handle) -and ![WxWindow]::IsIconic($handle)) { return }
    try { Enter-SendWindow $grant $true } catch {
        if ($_.Exception.Message -in 'window-in-tray','gone','typing-deferred') { throw }
        throw 'chat-foreground'
    }
    if ((Resolve-Grant $grant) -ne $handle) { throw 'gone' }
    if (!$requireList) { return }
    # Qt can expose the HWND before its list. Retry only the read-only probe.
    $readyBy=[DateTime]::UtcNow.AddSeconds(3)
    while ($true) {
        try { $null=Get-WxPage $grant; return }
        catch {
            if ($_.Exception.Message -ne 'chat-list' -or [DateTime]::UtcNow -ge $readyBy) { throw }
        }
        Start-Sleep -Milliseconds 150
    }
}
function Read-Window($grant,[bool]$directory=$false) {
    $handle=Resolve-Grant $grant
    if (!$handle) { return @{status='微信窗口已关闭或更换，请重新选择窗口';expired=$true} }
    if ($directory -and ![WxWindow]::IsWindowVisible($handle)) {
        Restore-WxReadWindow $grant $handle $true
    } elseif ([WxWindow]::IsIconic($handle)) {
        [void][WxWindow]::ShowWindowAsync($handle,9) # SW_RESTORE, only after consent.
        for ($i=0; $i -lt 15 -and [WxWindow]::IsIconic($handle); $i++) { Start-Sleep -Milliseconds 100 }
    }
    if (![WxWindow]::IsWindowVisible($handle) -or [WxWindow]::IsIconic($handle)) { return @{status='请先打开并还原已授权的微信主窗口'} }
    # Qt may populate its accessibility tree shortly after the picker closes or the window is restored.
    $readyBy=[DateTime]::UtcNow.AddSeconds(3)
    do {
        if (!(Resolve-Grant $grant)) { return @{status='微信窗口已关闭或更换，请重新选择窗口';expired=$true} }
        $root=[Windows.Automation.AutomationElement]::FromHandle($handle)
        if (!$root -or $root.Current.ProcessId -ne $grant.pid) { return @{status='微信窗口暂时不可读取'} }
        if ($root.Current.ClassName -in 'WeChatLoginWndForPC','mmui::LoginWindow' -or [WxWindow]::ClassName($handle) -eq 'WeChatLoginWndForPC') {
            return @{status='请在本机微信客户端登录，再重新选择主窗口';expired=$true}
        }
        $list=Find-SessionList $root
        if ($list) { break }
        Start-Sleep -Milliseconds 200
    } while ([DateTime]::UtcNow -lt $readyBy)
    if (!$list -and $root.Current.ClassName -match '^Qt\d+QWindow') {
        try {
            $visual=Read-VisualSessions $grant $handle
            if ($visual) { return $visual }
        } catch { } # Older Windows installations may lack WinRT OCR.
    }
    if (!$list -or $list.Current.ProcessId -ne $grant.pid) {
        return @{status='未能读取会话列表';notice='请打开微信聊天页，展开左侧会话列表并滚到顶部后点击刷新。若仍失败，微信可能未提供无障碍控件或本机无法识别列表。'}
    }
    if ($directory) {
        try { return @{status='已连接';rows=@((Get-WxPage $grant).rows | Where-Object { !$_.cut })} }
        catch { return @{status='已连接';notice='当前会话列表不可读取，请在微信中打开聊天页。'} }
    }
    $scroll=$null
    if ($list.TryGetCurrentPattern([Windows.Automation.ScrollPattern]::Pattern,[ref]$scroll) -and $scroll.Current.VerticalScrollPercent -gt 0.1) {
        return @{status='已连接';notice='请将本机微信会话列表滚动到顶部后再检查，本次没有读取摘要。'}
    }
    $area=$list.Current.BoundingRectangle
    $ui=[Windows.Automation.AutomationElement]
    $candidate=[Windows.Automation.OrCondition]::new([Windows.Automation.Condition[]]@(
        (Property-Is $ui::ControlTypeProperty ([Windows.Automation.ControlType]::ListItem)),
        (Property-Is $ui::ClassNameProperty 'mmui::ChatSessionItem'),
        (Property-Is $ui::ClassNameProperty 'mmui::ChatSessionItemView')
    ))
    $items=$list.FindAll('Descendants',$candidate)
    $rows=@()
    foreach ($item in $items) {
        if ($item.Current.IsOffscreen -or $item.Current.ProcessId -ne $grant.pid) { continue }
        $bounds=$item.Current.BoundingRectangle
        if ($bounds.Height -le 0 -or $bounds.Width -le 0 -or $bounds.Top -lt ($area.Top-1) -or $bounds.Bottom -gt ($area.Bottom+1) -or $bounds.Right -le $area.Left -or $bounds.Left -ge $area.Right) { continue }
        $row=Read-Row $item
        if ($row) { $rows+= $row }
    }
    if (!(Resolve-Grant $grant)) { return @{status='微信窗口已关闭或更换，请重新选择窗口';expired=$true} }
    if (!$rows.Count) { return @{status='已连接';notice='已识别微信会话列表，当前没有可读取的可见会话条目。'} }
    $pinned=@($rows | Where-Object pinned)
    if (!$pinned.Count) { $pinned=@($rows | Select-Object -First 5) }
    $result=@{status='已连接';rows=$pinned}
    if (!($pinned | Where-Object preview)) { $result.notice='本次读取到会话名称，微信窗口没有提供可单独识别的预览文本。' }
    return $result
}
function Get-ChatRecipient($root,$processId,[string]$recipient,[bool]$allowOpenSuffix=$false) {
    $exact=@(); $suffix=@()
    $allowSuffix=[Globalization.StringInfo]::ParseCombiningCharacters($recipient).Length -ge 2
    $sessions=Find-SessionList $root
    if ($sessions -and $sessions.Current.ProcessId -eq $processId) {
        $ae=[Windows.Automation.AutomationElement]
        $rows=$sessions.FindAll('Descendants',(Property-Is $ae::ControlTypeProperty ([Windows.Automation.ControlType]::ListItem)))
        $area=$sessions.Current.BoundingRectangle
        foreach ($row in $rows) {
            $current=$row.Current
            if ($current.IsOffscreen -or $current.ProcessId -ne $processId -or $current.BoundingRectangle.IsEmpty -or
                !$area.IntersectsWith($current.BoundingRectangle)) { continue }
            $name=(Read-Row $row).name
            if (!$name) { continue }
            if ([string]::Equals($name,$recipient,[StringComparison]::Ordinal)) { $exact+= @{name=$name;row=$row} }
            elseif ($allowSuffix -and $name.EndsWith($recipient,[StringComparison]::Ordinal)) { $suffix+= @{name=$name;row=$row} }
        }
    }
    if ($exact.Count -gt 1) { throw 'chat-ambiguous' }
    if (Test-RecipientTitle $root $processId $recipient) { return $recipient }
    $options=if ($exact.Count) { ,$exact } else { ,$suffix }
    if ($options.Count -gt 1) { throw 'chat-ambiguous' }
    if (!$options.Count -and $allowSuffix -and $allowOpenSuffix) {
        $ae=[Windows.Automation.AutomationElement]
        $heading=Find-SendElement $root $ae::AutomationIdProperty 'content_view.top_content_view.title_h_view.left_v_view.left_content_v_view.left_ui_.big_title_line_h_view.current_chat_name_label' $processId
        if ($heading) {
            $openName=$heading.Current.Name
            if ($openName -and $openName.EndsWith($recipient,[StringComparison]::Ordinal) -and
                (Test-RecipientTitle $root $processId $openName)) { return $openName }
        }
    }
    if ($options.Count -ne 1) { throw 'chat-target' }
    $candidate=$options[0]; $name=$candidate.name
    if (![string]::Equals((Read-Row $candidate.row).name,$name,[StringComparison]::Ordinal) -or
        ![string]::Equals($candidate.row.Current.AutomationId,'session_item_'+$name,[StringComparison]::Ordinal)) { throw 'chat-target' }
    return $name
}
function Find-ChatTranscript($root,$processId) {
    $list=Find-SendElement $root ([Windows.Automation.AutomationElement]::AutomationIdProperty) 'chat_message_list' $processId
    if ($list -and $list.Current.ControlType -eq [Windows.Automation.ControlType]::List -and
        $list.Current.ClassName -ceq 'mmui::RecyclerListView' -and !$list.Current.BoundingRectangle.IsEmpty) { return $list }
}
function Get-ChatBubbles($list,$processId) {
    $area=$list.Current.BoundingRectangle
    $items=$list.FindAll('Children',(Property-Is ([Windows.Automation.AutomationElement]::ControlTypeProperty) ([Windows.Automation.ControlType]::ListItem)))
    foreach ($item in $items) {
        $row=$item.Current
        if ($row.ProcessId -ne $processId -or $row.IsOffscreen -or $row.ClassName -cnotin 'mmui::ChatTextItemView','mmui::ChatImageItemView' -or
            $row.AutomationId -cnotmatch '(?:^|\.)chat_bubble_item_view$') { continue }
        $rect=$row.BoundingRectangle
        if ($rect.IsEmpty -or $rect.Height -le 0 -or $rect.Width -le 0 -or $rect.Top -lt $area.Top-1 -or
            $rect.Bottom -gt $area.Bottom+1 -or $rect.Left -lt $area.Left-1 -or $rect.Right -gt $area.Right+1) { continue }
        $id=$item.GetRuntimeId() -join '.'
        if (!$id) { throw 'chat-changed' }
        # Do not access the previous conversation's text when collecting IDs before a switch.
        @{id=$id; element=$item; rect=$rect; isImage=($row.ClassName -ceq 'mmui::ChatImageItemView')}
    }
}
function Add-ChatImagePreviews($packet,$handle,$list,$images) {
    # Keep the existing 256 KiB pipe limit, including escaped text and JSON.
    $remaining=144*1024
    foreach ($image in $images) {
        $r=$image.row.rect
        if ($image.row.element.Current.BoundingRectangle -ne $r) { throw 'chat-changed' }
        $url=[WxWindow]::ImagePreview($handle,$r.Left,$r.Top,$r.Right,$r.Bottom,$image.message.direction)
        if ($url -and $url.Length -le $remaining) {
            $image.message.imagePreview=$url
            $remaining-=$url.Length
        }
    }
    # A scroll, a recycled Qt row or a switch during capture invalidates the snapshot.
    $root=Get-SendRoot $packet.window
    $checked=Find-ChatTranscript $root $packet.window.pid
    if (!$checked -or ![Windows.Automation.Automation]::Compare($list,$checked)) { throw 'chat-changed' }
    $current=@(Get-ChatBubbles $checked $packet.window.pid)
    foreach ($image in $images) {
        $row=$current[$image.index]
        if (!$row.isImage -or $row.id -cne $image.row.id -or $row.rect -ne $image.row.rect) { throw 'chat-changed' }
    }
    Assert-WxSelected $packet
}
function Test-WxHistoryStamp([string]$text) {
    # Match only a whole label on a time separator, never a message body.
    $day='(?:今天|昨天|前天|(?:星期|周)[日一二三四五六天]|(?:\d{4}[年./-])?\d{1,2}[月./-]\d{1,2}日?(?:\s*(?:星期|周)[日一二三四五六天])?)'
    $clock='(?:凌晨|早上|上午|中午|下午|晚上)?\s*(?:[01]?\d|2[0-3])[:：][0-5]\d(?:[:：][0-5]\d)?'
    return $text -match "^($day(\s*$clock)?|$clock)$"
}
function New-WxHistoryGuard($packet,$list) {
    $handle=Resolve-Grant $packet.window
    if (!$handle) { throw 'gone' }
    return @{input=[WxWindow+TranscriptInput]::new($handle);until=[DateTime]::UtcNow.AddSeconds(90);repeat=1}
}
function Assert-WxHistoryList($packet,$list) {
    Assert-WxSelected $packet
    $root=Get-SendRoot $packet.window
    $current=Find-ChatTranscript $root $packet.window.pid
    if (!$current -or ![Windows.Automation.Automation]::Compare($list,$current)) { throw 'chat-changed' }
}
function Get-WxHistoryPage($packet,$list) {
    Assert-WxHistoryList $packet $list
    $handle=Resolve-Grant $packet.window
    if (!$handle) { throw 'gone' }
    $area=$list.Current.BoundingRectangle
    if ($area.IsEmpty -or $area.Height -lt 36 -or $area.Width -lt 32) { throw 'chat-list' }
    $rows=@(); $covered=@(); $slots=[Collections.Generic.List[int]]::new()
    $items=$list.FindAll('Children',(Property-Is ([Windows.Automation.AutomationElement]::ControlTypeProperty) ([Windows.Automation.ControlType]::ListItem)))
    foreach ($item in $items) {
        $c=$item.Current
        $rect=$c.BoundingRectangle
        if ($c.ProcessId -ne $packet.window.pid -or $c.IsOffscreen -or $rect.IsEmpty -or
            $rect.Bottom -le $area.Top -or $rect.Top -ge $area.Bottom -or $rect.Width -le 0 -or $rect.Height -le 0 -or
            $rect.Left -lt $area.Left-1 -or $rect.Right -gt $area.Right+1) { continue }
        $id=$item.GetRuntimeId() -join '.'
        if (!$id) { throw 'chat-changed' }
        $row=@{id=$id;top=[int]($rect.Top-$area.Top);bottom=[int]($rect.Bottom-$area.Top);kind=$c.ClassName}
        if ($c.ClassName -ceq 'mmui::ChatItemView') {
            # System notices also have this class. Only accept a whole time label.
            $label=([string]$c.Name).Trim()
            if ($label.Length -le 48 -and (Test-WxHistoryStamp $label)) { $row.stamp=$label }
        } elseif ($c.ClassName -cin 'mmui::ChatTextItemView','mmui::ChatImageItemView' -and
                  $c.AutomationId -cmatch '(?:^|\.)chat_bubble_item_view$') {
            $row.sawTop=$rect.Top -ge $area.Top-1
            $row.sawBottom=$rect.Bottom -le $area.Bottom+1
            $body=if ($c.ClassName -ceq 'mmui::ChatImageItemView') { '[图片]' } else { $c.Name }
            if ([string]::IsNullOrWhiteSpace($body)) {
                # Keep the geometry when a clipped control has not exposed
                # its value yet. Never synthesize a body for it.
                if ($row.sawTop -and $row.sawBottom) { continue }
            } elseif ($row.sawTop -and $row.sawBottom) {
                $row.message=@{text=$body}
            } else {
                # An upper edge may show the avatar of an oversized bubble.
                # A partial row never grants preview or reply access.
                $row.partial=@{text=$body}
            }
            $end=[Math]::Min([double]$area.Bottom,[double]$rect.Bottom)
            if ($row.sawTop -and $end-$rect.Top -ge 38 -and ($row.message -or $row.partial)) {
                $value=if ($row.message) { $row.message } else { $row.partial }
                $side=[WxWindow]::BubbleDirection($handle,$rect.Left,$rect.Top,$rect.Right,$end)
                if ($side -cin 'incoming','outgoing') { $value.direction=$side }
                elseif ($side -ceq 'covered') {
                    $slots.AddRange([int[]]@($rect.Left,$rect.Top,$rect.Right,$end))
                    $covered+=@{value=$value;item=$item;rect=$rect;id=$id;kind=$row.kind}
                }
            }
        } elseif ($c.ClassName -cnotmatch '^mmui::Chat[A-Za-z]+ItemView$') { continue }
        # Retain unsupported cells as geometry-only anchors. Their text never
        # enters the result or the message count.
        $rows+=$row
    }
    Assert-WxHistoryList $packet $list
    if ($covered.Count -and (Resolve-Grant $packet.window) -eq $handle -and $list.Current.BoundingRectangle -eq $area) {
        $sides=[WxWindow]::HistoryBubbleDirections($handle,$slots.ToArray())
        if ($sides -and $sides.Length -eq $covered.Count) {
            for ($i=0; $i -lt $covered.Count; $i++) {
                if ($sides[$i] -cnotin 'incoming','outgoing') { continue }
                $record=$covered[$i]
                try {
                    $current=$record.item.Current
                    if ($current.ProcessId -ne $packet.window.pid -or $current.IsOffscreen -or
                        $current.BoundingRectangle -ne $record.rect -or $current.ClassName -cne $record.kind -or
                        ($record.item.GetRuntimeId() -join '.') -cne $record.id -or
                        ($record.kind -ceq 'mmui::ChatTextItemView' -and $current.Name -cne $record.value.text)) { continue }
                    $record.value.direction=$sides[$i]
                } catch { continue } # Scrolled out during rendering. Leave the direction unset.
            }
        }
        Assert-WxHistoryList $packet $list
    }
    $rows=@($rows | Sort-Object { $_.top })
    # Qt recycles runtime ids. A position match after restoration must survive
    # new ids, but changes to text, type or coordinates must invalidate it.
    $mark=($rows | ForEach-Object { "$($_.top)/$($_.bottom)/$($_.kind)/$($_.stamp)/$($_.message.text.Length)/$($_.message.text)/$($_.partial.text)" }) -join '|'
    $atTop=$rows.Count -gt 0 -and [Math]::Abs($rows[0].top) -le 1
    $fits=$atTop -and $rows[-1].bottom -lt $area.Height-2
    $cutBottom=$rows.Count -gt 0 -and $rows[-1].bottom -gt $area.Height+1
    return @{rows=$rows;mark=$mark;area=$area;handle=$handle;atTop=$atTop;fits=$fits;seekLatest=$true;cutBottom=$cutBottom}
}
function Move-WxHistoryPage($packet,$list,$page,[int]$direction,$guard) {
    if ([DateTime]::UtcNow -ge $guard.until) { throw 'scan-timeout' }
    Assert-WxHistoryList $packet $list
    $area=$list.Current.BoundingRectangle
    if ($area -ne $page.area -or (Resolve-Grant $packet.window) -ne $page.handle) { throw 'chat-changed' }
    if ($guard.input.Changed()) { throw 'scan-user' }
    if ($guard.input.VerifyPosition) {
        $guard.input.VerifyPosition=$false
        $check=Get-WxHistoryPage $packet $list
        if ($check.mark -cne $page.mark -or $check.area -ne $area -or $check.handle -ne $page.handle) { throw 'scan-user' }
    }
    # Qt can treat a large wheel delta as a single 50px step. Use short
    # guarded batches and check the resulting overlap every time.
    for ($i=0; $i -lt $guard.repeat; $i++) {
        if ($i) {
            Start-Sleep -Milliseconds 10
            if ($area -ne $list.Current.BoundingRectangle -or (Resolve-Grant $packet.window) -ne $page.handle) { throw 'chat-changed' }
            if ($i%4 -eq 0) { Assert-WxHistoryList $packet $list }
        }
        if ($guard.input.Changed()) { throw 'scan-user' }
        if (![WxWindow]::WheelList($page.handle,[int]($area.Left+$area.Width*0.5),[int]($area.Top+$area.Height*0.5),($direction*120))) { throw 'scan-scroll' }
    }
    Start-Sleep -Milliseconds 210
    $next=Get-WxHistoryPage $packet $list
    if ($next.mark -ceq $page.mark) {
        Start-Sleep -Milliseconds 210
        $next=Get-WxHistoryPage $packet $list
    }
    if ($guard.input.Changed()) { throw 'scan-user' }
    return $next
}
function Read-WxHistoryAgain($packet,$list,$page,$guard) {
    # The first UIA snapshot can fall between two Qt layouts while WeChat
    # loads an older block. Wait in place before trying any reverse motion.
    if ([DateTime]::UtcNow -ge $guard.until) { throw 'scan-timeout' }
    if ($guard.input.Changed()) { throw 'scan-user' }
    Start-Sleep -Milliseconds 320
    $next=Get-WxHistoryPage $packet $list
    if ($page.area -ne $next.area -or $page.handle -ne $next.handle) { throw 'chat-changed' }
    if ($guard.input.Changed()) { throw 'scan-user' }
    return $next
}
function Get-WxHistoryOverlap($older,$newer,[bool]$samePosition=$false) {
    # Match an ordered suffix/prefix, never globally deduplicate bodies or Qt ids.
    $rebuilt=0
    for ($n=[Math]::Min($older.Count,$newer.Count); $n -gt 0; $n--) {
        if ($samePosition -and $n -ne $newer.Count) { break }
        $valid=$true; $same=0
        for ($i=0; $i -lt $n; $i++) {
            $a=$older[$older.Count-$n+$i]; $b=$newer[$i]
            if ($a.id -ceq $b.id) { $same++ }
            $sideA=if ($a.message) { $a.message.direction } else { $a.partial.direction }
            $sideB=if ($b.message) { $b.message.direction } else { $b.partial.direction }
            if ($a.kind -cne $b.kind -or $a.stamp -cne $b.stamp -or
                ($sideA -and $sideB -and $sideA -cne 'unknown' -and $sideB -cne 'unknown' -and $sideA -cne $sideB) -or
                ($a.partial -and $b.partial -and $a.partial.text -cne $b.partial.text) -or
                ($a.partial -and $b.message -and $a.partial.text -cne $b.message.text) -or
                ($b.partial -and $a.message -and $b.partial.text -cne $a.message.text) -or
                ($a.message -and $b.message -and $a.message.text -cne $b.message.text)) {
                $valid=$false; break
            }
        }
        if (!$valid) { continue }
        if ($same -eq $n) { return $n }
        # Qt can rebuild some or all cells when it loads an older block.
        # Accept a unique alignment only with two distinct complete texts
        # and the same positive displacement of every edge, including clips.
        if ($n -lt 2) { continue }
        $dy=$older[$older.Count-$n].top-$newer[0].top
        if ($dy -lt 0 -or (!$samePosition -and !$dy) -or ($samePosition -and $dy)) { continue }
        $texts=[Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
        for ($i=0; $i -lt $n; $i++) {
            $a=$older[$older.Count-$n+$i]; $b=$newer[$i]
            if ([Math]::Abs($a.top-$b.top-$dy) -gt 1 -or [Math]::Abs($a.bottom-$b.bottom-$dy) -gt 1) {
                $valid=$false; break
            }
            if ($a.kind -ceq 'mmui::ChatTextItemView' -and $a.message -and $b.message) {
                [void]$texts.Add($a.message.text)
            }
        }
        if ($valid -and $texts.Count -ge 2) {
            if ($rebuilt) { return 0 }
            $rebuilt=$n
        }
    }
    return $rebuilt
}
function Find-WxHistoryAnchor($rows,$known) {
    # Loading another block can rebuild every Qt id. A reverse wheel step
    # need not land on the old pixel offset. Look for a unique, complete
    # viewport inside the verified run, never just a matching row or id.
    $texts=[Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
    foreach ($row in $rows) {
        if ($row.kind -ceq 'mmui::ChatTextItemView' -and $row.message) { [void]$texts.Add($row.message.text) }
    }
    if ($texts.Count -lt 2) { return }
    $match=$null
    for ($start=0; $start -le $known.Count-$rows.Count; $start++) {
        $valid=$true
        for ($i=0; $i -lt $rows.Count; $i++) {
            $a=$rows[$i]; $b=$known[$start+$i]
            # Verified rows came from different screens. Compare heights,
            # not their absolute positions or the recycled control ids.
            if ($a.kind -cne $b.kind -or $a.stamp -cne $b.stamp -or
                [Math]::Abs(($a.bottom-$a.top)-($b.bottom-$b.top)) -gt 1 -or
                ($i -and [Math]::Abs($a.top-$rows[$i-1].bottom) -gt 1)) { $valid=$false; break }
            $value=if ($a.message) { $a.message } else { $a.partial }
            if ($value) {
                if (!$b.message -or $value.text -cne $b.message.text -or
                    ($value.direction -cin 'incoming','outgoing' -and $b.message.direction -cin 'incoming','outgoing' -and
                     $value.direction -cne $b.message.direction)) { $valid=$false; break }
            } elseif ($b.message -or $b.partial) { $valid=$false; break }
        }
        if ($valid) {
            if ($null -ne $match) { return }
            $match=$start
        }
    }
    return $match
}
function Repair-WxHistoryGap($packet,$list,$page,$previous,$guard,$probe,$known) {
    # A large batch may cross a whole page while older rows are loading.
    # Recheck the same window first, then walk toward the last verified page.
    # The page count, retry count and overall request deadline are all bounded.
    $guard.repeat=1
    $height=$previous.area.Height
    $stride=if ($probe -gt 0) { $probe } else { $height/10 }
    $budget=[Math]::Min(32,[Math]::Max(12,[int][Math]::Ceiling(2.5*$height/$stride)))
    $until=[DateTime]::UtcNow.AddSeconds(16)
    $retries=0
    $page=Read-WxHistoryAgain $packet $list $page $guard
    for ($i=0; $i -le $budget -and [DateTime]::UtcNow -lt $until; $i++) {
        if ($page.mark -ceq $previous.mark) {
            # A reload can replace even the controls of the old viewport.
            # Require an exact, stable match before using the new IDs. Never
            # append these rows twice or trust an all-image rebuild.
            if ($retries -ge 2 -or $i -eq $budget) { break }
            $page=Read-WxHistoryAgain $packet $list $page $guard
            if ($page.mark -ceq $previous.mark) {
                if (!$page.rows.Count -or $page.rows.Count -ne $previous.rows.Count -or
                    (Get-WxHistoryOverlap $page.rows $previous.rows $true) -ne $previous.rows.Count) { break }
                $previous=$page
                $retries++
                $page=Move-WxHistoryPage $packet $list $previous -1 $guard
                continue
            }
        }
        $join=Get-WxHistoryOverlap $page.rows $previous.rows
        if ($join) {
            $dy=$page.rows[$page.rows.Count-$join].top-$previous.rows[0].top
            if ($dy -le 0) { break }
            if ($dy -le $height*0.65) {
                return @{page=$page;overlap=$join}
            }
        }
        if ($i -and !$join -and $known) {
            $anchor=Find-WxHistoryAnchor $page.rows $known
            if ($null -ne $anchor) {
                $check=Read-WxHistoryAgain $packet $list $page $guard
                if ($check.mark -ceq $page.mark -and (Find-WxHistoryAnchor $check.rows $known) -eq $anchor) {
                    return @{page=$check;anchor=$anchor}
                }
                $page=$check
                continue
            }
        }
        if ($i -eq $budget -or (!$join -and !$known -and (Get-WxHistoryOverlap $previous.rows $page.rows))) { break }
        $next=Move-WxHistoryPage $packet $list $page 1 $guard
        if ($next.mark -ceq $page.mark) { break }
        $page=$next
    }
    return @{page=$page;overlap=0}
}
function Get-WxHistoryOffset($page,$target) {
    # The starting position may be on either side of the current view.
    # A shared row gives the signed distance even when a wheel batch was
    # clipped at the newest edge. Never use this estimate to merge messages.
    $n=Get-WxHistoryOverlap $page.rows $target.rows
    if ($n) { return $page.rows[$page.rows.Count-$n].top-$target.rows[0].top }
    $n=Get-WxHistoryOverlap $target.rows $page.rows
    if ($n) { return $page.rows[0].top-$target.rows[$target.rows.Count-$n].top }
}
function Read-WxHistory($packet,$list,$initial,$ids,$deadline=[DateTime]::UtcNow.AddSeconds(110)) {
    $guard=New-WxHistoryGuard $packet $list
    if ($guard.until -gt $deadline.AddSeconds(-15)) { $guard.until=$deadline.AddSeconds(-15) }
    $first=Get-WxHistoryPage $packet $list
    $h=@{version=2;maxMessages=100;screens=1;visibleCount=0;restored=$true;reason='unverified'}
    $unverifiedReason='empty'
    # Bind previews and delegated reply context to the original stable viewport
    # by id. The Qt provider can enumerate its children out of visual order.
    $byId=@{}
    foreach ($row in $first.rows) {
        if (!$row.message) { continue }
        if ($byId.ContainsKey($row.id)) { throw 'chat-changed' }
        $byId[$row.id]=$row
    }
    if ($byId.Count -ne $initial.messages.Count -and !$initial.truncated) { throw 'chat-changed' }
    for ($i=0; $i -lt $initial.messages.Count; $i++) {
        $row=$byId[$ids[$i]]; $m=$initial.messages[$i]
        if (!$row -or $row.visible) { throw 'chat-changed' }
        if ($row.message.text -cne $m.text) {
            if (!$initial.truncated -or !$row.message.text.StartsWith($m.text,[StringComparison]::Ordinal)) { throw 'chat-changed' }
            continue
        }
        if ($row.message.direction -cin 'incoming','outgoing') {
            if ($m.direction -cin 'incoming','outgoing' -and $m.direction -cne $row.message.direction) { throw 'chat-changed' }
            $m.direction=$row.message.direction
        }
        $row.message=$m; $row.visible=$true
    }

    $page=$first; $seek=0; $steps=@(); $all=@(); $unit=0; $probe=0; $slow=0
    $fallback=@(); $lastAnchorCount=-1
    $guard.repeat=1
    try {
        # A newly opened Qt list may still be empty. Give it time to bind,
        # then request older rows once before seeking the newest edge. Rows
        # loaded this way were not in the original visible/reply context.
        if ($first.seekLatest -and !$first.rows.Count) {
            $page=Read-WxHistoryAgain $packet $list $page $guard
            if (!$page.rows.Count) {
                $page=Move-WxHistoryPage $packet $list $page -1 $guard
                $page=Read-WxHistoryAgain $packet $list $page $guard
            }
            if ($page.rows.Count) { $first=$page }
        }
        # The user may have left this conversation scrolled up. Seek the
        # newest edge before counting. Never append the intervening pages.
        if ($first.seekLatest) {
            while ($true) {
                $next=Move-WxHistoryPage $packet $list $page 1 $guard
                if ($next.mark -ceq $page.mark) {
                    if ($next.cutBottom) { throw 'scan-bottom' }
                    break
                }
                $taken=$guard.repeat
                $overlap=Get-WxHistoryOverlap $page.rows $next.rows
                if ($overlap) {
                    $shift=$page.rows[$page.rows.Count-$overlap].top-$next.rows[0].top
                    if (!$seek) { $unit=$shift }
                    elseif ($unit -gt 0 -and $shift -gt 0 -and $shift%$unit -eq 0) {
                        $taken=[Math]::Min($taken,[int]($shift/$unit))
                    }
                }
                $page=$next; $seek+=$taken; $h.restored=$false
                # Skip in larger batches only while seeking the newest edge.
                if ($page.area) { $guard.repeat=12 }
            }
        }
        $guard.repeat=1
        $latest=$page.mark
        $all=@($page.rows)
        while ($all.Count) {
            # Count verified bubbles after merging, never per page.
            $count=0; $total=0
            foreach ($row in $all) {
                if ($row.message) { $count++; $total+=$row.message.text.Length }
            }
            if ($count -ge $h.maxMessages) { $h.reason='limit'; break }
            if ($total -gt 120000) { $h.reason='size'; break }
            $next=Move-WxHistoryPage $packet $list $page -1 $guard
            if ($next.mark -ceq $page.mark -and $page.area -and !$page.fits) {
                $next=Read-WxHistoryAgain $packet $list $page $guard
                if ($next.mark -ceq $page.mark) {
                    # Probe a stalled page once. Do not leave a long read in
                    # single-tick mode after the client resumes loading.
                    if ($guard.repeat -gt 1) { $slow=3 }
                    $guard.repeat=1
                    $next=Move-WxHistoryPage $packet $list $page -1 $guard
                }
            }
            if ($next.mark -ceq $page.mark) {
                if ($page.fits -or ($h.screens -gt 1 -and $page.atTop)) { $h.reason='start' }
                else { $unverifiedReason='stationary' }
                break
            }
            $steps+=$guard.repeat
            $previous=$page; $page=$next
            $h.restored=$page.mark -ceq $first.mark
            # Use actual adjacent viewports. Merged rows may carry positions
            # from earlier pages, especially for bubbles clipped at the edges.
            $n=Get-WxHistoryOverlap $next.rows $previous.rows
            if ($n -and $previous.area) {
                # A single oversized row can share a runtime ID even when
                # the two windows have no pixels in common.
                $dy=$next.rows[$next.rows.Count-$n].top-$previous.rows[0].top
                if ($dy -le 0 -or $dy -ge $previous.area.Height) { $n=0 }
            }
            if (!$n -and $previous.area) {
                $known=if ($all.Count -gt $lastAnchorCount) { ,$all }
                $repair=Repair-WxHistoryGap $packet $list $page $previous $guard $probe $known
                $page=$repair.page
                $n=$repair.overlap
                $slow=3
                $h.restored=$page.mark -ceq $first.mark
                $next=$page
                if ($null -ne $repair.anchor) {
                    # Replay the discarded prefix with fresh ids. Keep the
                    # previous verified result if the replay is interrupted.
                    $lastAnchorCount=$all.Count
                    $fallback=$all
                    $all=@($all[$repair.anchor..($all.Count-1)])
                    $guard.repeat=1
                    continue
                }
            }
            if (!$n) { $unverifiedReason='gap'; break }
            $prefix=$next.rows.Count-$n
            # A row may appear on three or more pages. A missing observation
            # in the middle cannot erase an earlier verified direction.
            for ($i=0; $i -lt $n; $i++) {
                $known=$all[$i]; $fresh=$next.rows[$prefix+$i]
                $a=if ($known.message) { $known.message.direction } else { $known.partial.direction }
                $b=if ($fresh.message) { $fresh.message.direction } else { $fresh.partial.direction }
                if ($a -cin 'incoming','outgoing' -and $b -cin 'incoming','outgoing' -and $a -cne $b) {
                    $unverifiedReason='gap'; $n=0; break
                }
            }
            if (!$n) { break }
            $pixels=$page.rows[$prefix].top-$previous.rows[0].top
            if ($slow) {
                $slow--
                $guard.repeat=if ($slow) { 1 } else { 2 }
            } elseif ($page.area -and $pixels -gt 0) {
                # Start with a conservative allowance for acceleration.
                # A 37px probe can become 205px for three ticks. Then use
                # observed displacement to adjust to the actual wheel speed.
                if ($guard.repeat -eq 1) {
                    $probe=$pixels
                    $stride=[Math]::Max(84,2*$probe)
                    $extra=[int][Math]::Floor(($page.area.Height*0.55-$probe)/$stride)
                    $guard.repeat=[Math]::Max(1,[Math]::Min(6,1+$extra))
                } elseif ($pixels -gt $page.area.Height*0.65) {
                    $guard.repeat--
                } elseif ($guard.repeat -lt 8 -and $probe -gt 0) {
                    $stride=[Math]::Max([double]$probe,($pixels-$probe)/($guard.repeat-1))
                    if ($pixels+$stride -le $page.area.Height*0.63) { $guard.repeat++ }
                }
            }
            for ($i=0; $i -lt $n; $i++) {
                $known=$all[$i]; $fresh=$next.rows[$prefix+$i]
                if ($known.message) {
                    $side=if ($fresh.message) { $fresh.message.direction } else { $fresh.partial.direction }
                    if ($known.message.direction -cnotin 'incoming','outgoing' -and $side -cin 'incoming','outgoing') {
                        $known.message.direction=$side
                    }
                    continue
                }
                if ($fresh.message) {
                    if ($fresh.message.direction -cnotin 'incoming','outgoing' -and $known.partial.direction -cin 'incoming','outgoing') {
                        $fresh.message.direction=$known.partial.direction
                    }
                    $all[$i]=$fresh
                } elseif ($known.partial -and $fresh.partial) {
                    # A tall bubble may never fit on one screen. Count it
                    # once after both edges were seen in a continuous run.
                    $prior=$previous.rows[$i]
                    if ($known.id -cne $fresh.id -or $known.partial.text -cne $fresh.partial.text -or
                        [Math]::Abs(($known.bottom-$known.top)-($fresh.bottom-$fresh.top)) -gt 1 -or
                        $fresh.top-$prior.top -ge $page.area.Height) {
                        $all[$i]=$fresh
                    } elseif ($known.sawBottom -and $fresh.sawTop) {
                        $all[$i]=$fresh.Clone()
                        $all[$i].message=$fresh.partial
                    }
                }
            }
            if ($prefix) { $all=@($next.rows[0..($prefix-1)])+$all }
            $h.screens++
        }
    } catch {
        switch ($_.Exception.Message) {
            'scan-user' { $h.reason='interrupted'; $h.restored=$false }
            'scan-timeout' { $h.reason='timeout' }
            'scan-bottom' { $unverifiedReason='bottom' }
            'scan-scroll' { $unverifiedReason='scroll' }
            default { throw }
        }
    }
    if ($fallback.Count -gt $all.Count) { $all=$fallback }
    if (!$h.restored -and $h.reason -ne 'interrupted') {
        $guard.until=[DateTime]::UtcNow.AddSeconds(36)
        if ($guard.until -gt $deadline) { $guard.until=$deadline }
        try {
            # Qt clips the last step at the top. If reversing it overshoots
            # the original position, the verified newest edge is our anchor.
            for ($i=$steps.Count-1; $i -ge 0; $i--) {
                # Long scans must leave time for the return trip too.
                $guard.repeat=if ($page.area -and $steps.Count -gt 4) { 12 } else { $steps[$i] }
                $next=Move-WxHistoryPage $packet $list $page 1 $guard
                if ($next.mark -ceq $first.mark) { $h.restored=$true; break }
                if ($next.mark -ceq $page.mark) { break }
                $page=$next
                if ($page.mark -ceq $latest) { break }
            }
            if (!$h.restored -and $seek -and (!$steps.Count -or $page.mark -ceq $latest)) {
                $remaining=$seek; $corrections=0; $distance=[double]::PositiveInfinity
                while ($true) {
                    $offset=if ($unit -gt 0 -and $page.area) { Get-WxHistoryOffset $page $first }
                    if ($null -ne $offset) {
                        # Prefer the nearest reachable wheel position over
                        # replaying an accelerated or partly clipped batch.
                        if ([Math]::Abs($offset) -le $unit/2 -or [Math]::Abs($offset) -ge $distance -or $corrections -ge 18) { break }
                        $distance=[Math]::Abs($offset)
                        $corrections++
                        $direction=[Math]::Sign($offset)
                        $guard.repeat=[Math]::Max(1,[Math]::Min(6,[int][Math]::Floor($distance/(2.5*$unit))))
                    } elseif ($remaining -gt 0 -and !$corrections) {
                        $direction=-1
                        $guard.repeat=[Math]::Min(12,$remaining)
                        $remaining-=$guard.repeat
                    } else { break }
                    $next=Move-WxHistoryPage $packet $list $page $direction $guard
                    if ($next.mark -ceq $first.mark) { $h.restored=$true; break }
                    if ($next.mark -ceq $page.mark) { break }
                    $page=$next
                }
            }
        } catch {
            if ($_.Exception.Message -eq 'scan-user') { $h.reason='interrupted' }
            elseif ($_.Exception.Message -notin 'scan-timeout','scan-scroll') { throw }
        }
    }
    Assert-WxSelected $packet

    # A separator labels subsequent bubbles across page boundaries. It never
    # consumes a slot or establishes a date cutoff.
    $messages=@(); $stamp=$null; $clipped=$false
    foreach ($row in $all) {
        if ($row.stamp) { $stamp=$row.stamp }
        elseif ($row.message) {
            if ($stamp) { $row.message.time=$stamp }
            if ($row.visible) { $h.visibleCount++ } else { $h.visibleCount=0 }
            $messages+=$row.message
        } elseif ($row.kind -cin 'mmui::ChatTextItemView','mmui::ChatImageItemView') { $clipped=$true }
    }
    # The last scroll can add several rows beyond the cap. Keep the newest
    # suffix in chronological order, also respecting the native pipe budget.
    $keep=0; $length=0
    for ($i=$messages.Count-1; $i -ge 0 -and $keep -lt $h.maxMessages; $i--) {
        $length+=$messages[$i].text.Length
        if ($length -gt 120000) { $h.reason='size'; break }
        $keep++
    }
    if (!$keep) { $messages=@() }
    elseif ($keep -lt $messages.Count) { $messages=@($messages[($messages.Count-$keep)..($messages.Count-1)]) }
    $h.visibleCount=[Math]::Min($keep,$h.visibleCount)
    if ($h.reason -eq 'unverified') { $h.unverifiedReason=$unverifiedReason }
    $initial.messages=$messages
    $initial.truncated=$clipped -or $h.reason -ne 'start'
    $initial.history=$h
    return $initial
}
function Read-ChatWindow($packet,[IntPtr]$returnTo=[IntPtr]::Zero) {
    # Leave headroom for serialization under the 125s native call timeout.
    $readDeadline=[DateTime]::UtcNow.AddSeconds(115)
    $grant=$packet.window; $recipient=$packet.recipient
    # ConvertFrom-Json can materialize a JSON integer as Int32 or Int64.
    if (!([object]::Equals($grant.chatReadVersion,1) -or [object]::Equals($grant.chatReadVersion,[long]1))) { throw 'chat-permission' }
    if ($recipient -isnot [string] -or [string]::IsNullOrWhiteSpace($recipient) -or $recipient.Length -gt 200 -or
        $recipient -match '[\p{Cc}\p{Zl}\p{Zp}\u202A-\u202E\u2066-\u2069]') { throw 'chat-name' }
    $handle=Resolve-Grant $grant
    if (!$handle) { throw 'gone' }
    $historyRead=$packet.rowKey -and $packet.action -ceq 'read-chat' -and
        [object]::Equals($grant.history,$true) -and [object]::Equals($packet.includeHistory,$true)
    if ($historyRead) { $initialInput=[WxWindow]::InputTick() }
    Restore-WxReadWindow $grant $handle ([bool]$packet.rowKey)
    if ($packet.rowKey) { Assert-WxTarget $packet $true }
    try { $root=Get-SendRoot $grant } catch { throw 'chat-foreground' }
    $search=$false
    try { $name=Get-ChatRecipient $root $grant.pid $recipient $true } catch {
        if ($packet.rowKey -or $_.Exception.Message -ne 'chat-target' -or $recipient -cnotin '文件传输助手','传输助手') { throw }
        $search=$true
    }
    if ($packet.rowKey -and $name -cne $recipient) { throw 'chat-target' }
    $oldIds=[Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
    if ($search -or !(Test-RecipientTitle $root $grant.pid $name)) {
        $oldList=Find-ChatTranscript $root $grant.pid
        if ($oldList) {
            foreach ($bubble in (Get-ChatBubbles $oldList $grant.pid)) { [void]$oldIds.Add($bubble.id) }
        }
        try { Enter-SendWindow $grant $true } catch { if ($_.Exception.Message -eq 'window-in-tray') { throw }; throw 'chat-foreground' }
        if ($search) {
            try { $name=Open-SendRecipientFromSearch $grant $recipient $null } catch { throw 'chat-target' }
        } else {
            if (![string]::Equals((Get-ChatRecipient (Get-SendRoot $grant) $grant.pid $recipient $true),$name,[StringComparison]::Ordinal)) { throw 'chat-changed' }
            try { Open-SendRecipient $grant $name $packet.rowKey } catch { throw 'chat-target' }
        }
    }
    $deadline=[DateTime]::UtcNow.AddSeconds(3)
    if ($packet.rowKey) { Assert-WxSelected $packet }
    $previous=$null; $previousList=$null; $triedFocus=$false
    do {
        $root=Get-SendRoot $grant
        if (!(Test-RecipientTitle $root $grant.pid $name)) { throw 'chat-changed' }
        $list=Find-ChatTranscript $root $grant.pid
        if (!$list) { throw 'chat-list' }
        $rows=@(Get-ChatBubbles $list $grant.pid)
        $messages=@(); $ids=@(); $images=@(); $length=0; $truncated=$false; $stale=$false
        # Bound the result to the last visible message rows without changing the scroll position.
        for ($i=$rows.Count-1; $i -ge 0; $i--) {
            if ($oldIds.Contains($rows[$i].id)) { $stale=$true; break }
            $text=if ($rows[$i].isImage) { '[图片]' } else { $rows[$i].element.Current.Name }
            if ([string]::IsNullOrWhiteSpace($text)) { continue }
            if ($messages.Count -ge 40) { $truncated=$true; break }
            if ($length+$text.Length -gt 12000) {
                $truncated=$true
                if ($messages.Count) { break }
                $end=12000
                if ([char]::IsHighSurrogate($text[$end-1])) { $end-- }
                $text=$text.Substring(0,$end)
            }
            $message=@{text=$text}
            if ($packet.rowKey) {
                $rect=$rows[$i].rect
                $side=[WxWindow]::BubbleDirection($handle,$rect.Left,$rect.Top,$rect.Right,$rect.Bottom)
                if (!$historyRead -and $side -ceq 'covered' -and !$triedFocus -and [WxWindow]::GetForegroundWindow() -ne $handle) {
                    # A refresh can start with Keepwork covering the current conversation.
                    # Focus only the verified transcript. The outer scope restores foreground.
                    Assert-WxSelected $packet
                    $triedFocus=$true
                    try { $list.SetFocus() } catch {}
                    $stale=$true
                    break
                }
                if ($side -cin 'incoming','outgoing') { $message.direction=$side }
                if ($rows[$i].isImage -and $message.direction -and $images.Count -lt 6 -and
                    [object]::Equals($grant.imagePreview,$true) -and [object]::Equals($packet.includeImagePreviews,$true)) {
                    $images+=@{index=$i;row=$rows[$i];message=$message}
                }
            }
            $messages=@($message) + $messages; $ids=@($rows[$i].id) + $ids; $length+=$text.Length
        }
        $root=Get-SendRoot $grant
        if (!(Test-RecipientTitle $root $grant.pid $name)) { throw 'chat-changed' }
        $checked=Find-ChatTranscript $root $grant.pid
        if (!$checked -or ![Windows.Automation.Automation]::Compare($list,$checked)) { throw 'chat-changed' }
        $result=@{verified=$true;recipient=$name;messages=$messages;truncated=$truncated}
        if (!$stale) {
            $signature=ConvertTo-Json -InputObject @($ids,$messages) -Depth 5 -Compress
            if ($previousList -and [Windows.Automation.Automation]::Compare($list,$previousList) -and
                [string]::Equals($previous,$signature,[StringComparison]::Ordinal)) {
                $verifiedRecipient=if ($search) { $name } else { $recipient }
                if (![string]::Equals((Get-ChatRecipient $root $grant.pid $verifiedRecipient $true),$name,[StringComparison]::Ordinal) -or
                    !(Test-RecipientTitle $root $grant.pid $name)) { throw 'chat-changed' }
                if (!(Resolve-Grant $grant)) { throw 'gone' }
                if ($packet.rowKey) { Assert-WxSelected $packet }
                if ($images.Count) { Add-ChatImagePreviews $packet $handle $list $images }
                if ($historyRead) {
                    # Opening a different row may briefly require the foreground.
                    # Give it back before the long scan, unless the user acted.
                    if ($returnTo -ne [IntPtr]::Zero -and $returnTo -ne $handle -and
                        [WxWindow]::GetForegroundWindow() -eq $handle -and $initialInput -eq [WxWindow]::InputTick()) {
                        [WxWindow]::ActivateWindow($returnTo,$handle)
                    }
                    return Read-WxHistory $packet $list $result $ids $readDeadline
                }
                return $result
            }
            $previous=$signature; $previousList=$list
        } else { $previous=$null; $previousList=$null }
        Start-Sleep -Milliseconds 130
    } while ([DateTime]::UtcNow -lt $deadline)
    throw 'chat-changed'
}
${wechatWindowSend}
function Get-WechatNoticeKey([string]$source, [string]$caption, [string]$body) {
    $digest=[Security.Cryptography.SHA256]::Create()
    try {
        $bytes=[Text.Encoding]::UTF8.GetBytes($source+[char]0+$caption+[char]0+$body)
        return [Convert]::ToBase64String($digest.ComputeHash($bytes))
    } finally { $digest.Dispose() }
}

function Test-CompleteNoticeName([string]$name) {
    return ($name.Length -gt 0 -and $name.Length -le 128 -and
        $name -notmatch '[\r\n\x00-\x1F]|…|\.\.\.|\[\d+条\]|[（(]\d+\+?[)）]$')
}

function Get-BalloonNotice([string]$caption, [string]$body, [string]$source) {
    # Only the balloon's actual caption can identify a conversation. The text
    # of a message can itself contain names, labels and arbitrary line breaks.
    $conversation=''; $kind='unknown'; $mention='unknown'
    if ($caption -match '^(群聊|私聊|联系人|Group chat|Private chat|Contact)\s*[:：]\s*([^\r\n]+)\z') {
        $label=$Matches[1]
        $candidate=$Matches[2].Trim()
        if (Test-CompleteNoticeName $candidate) {
            $conversation=$candidate
            $kind=if ($label -in '群聊','Group chat') { 'group' } else { 'private' }
        }
    } elseif ($caption -notmatch '^(?:新消息|你(?:有|收到)一条新消息|New message)\z') {
        return
    }
    if ($kind -eq 'group' -and $body -match '^\s*\[有人@我\]') { $mention='self' }
    $notice=@{conversation=$conversation;kind=$kind;mention=$mention;key=(Get-WechatNoticeKey $source $caption $body)}
    # A single plain preview can be compared to a separately verified native
    # group message. A digest keeps the popup body inside this process.
    if ($kind -eq 'group' -and $mention -eq 'unknown' -and $body.Length -gt 0 -and $body.Length -le 1000 -and
        $body -notmatch '[\r\n@＠…\[\]]|\.\.\.') {
        $notice.previewHash=Get-WechatNoticeKey 'group-preview' '' $body
    }
    return $notice
}

function Get-HoverNotices($panel, [int]$processId) {
    $ae=[Windows.Automation.AutomationElement]
    $cells=$panel.FindAll('Descendants',(Property-Is $ae::ClassNameProperty 'mmui::UnreadMessageHoverViewCell'))
    foreach ($cell in $cells) {
        $c=$cell.Current
        if ($c.ProcessId -ne $processId -or $c.IsOffscreen) { continue }
        $name=''
        $names=@($cell.FindAll('Descendants',[Windows.Automation.Condition]::TrueCondition) | Where-Object {
            $_.Current.ProcessId -eq $processId -and !$_.Current.IsOffscreen -and
                $_.Current.AutomationId -cmatch '(?:^|\.)unread_hover_session_name$'
        })
        if ($names.Count -eq 1) {
            $candidate=([string]$names[0].Current.Name).Trim()
            if (Test-CompleteNoticeName $candidate) { $name=$candidate }
        }
        # Hover can expose yesterday's unread messages. These rows can guide
        # an existing alert but cannot, on their own, start a new wake episode.
        @{conversation=$name;kind='unknown';mention='unknown';requiresAttention=$true;key=(Get-WechatNoticeKey 'hover' $name '')}
    }
}

function Get-HiddenWindowProbe($grant, $handle) {
    $ae=[Windows.Automation.AutomationElement]
    $processId=[int]$grant.pid
    $notices=New-Object System.Collections.Generic.List[object]
    foreach ($popup in [WxWindow]::ProcessWindows($processId)) {
        if ($popup -eq $handle -or ![WxWindow]::IsWindowVisible($popup)) { continue }
        if ([WxWindow]::ClassName($popup) -cnotmatch '^(Qt\d+QWindow(?:Tool|ToolTip)SaveBits|QBalloonTip|mmui::UnreadMessageHoverWindow)$') { continue }
        try {
            $root=$ae::FromHandle($popup)
            if ($root.Current.ProcessId -ne $processId -or $root.Current.IsOffscreen) { continue }
            $panel=$root
            if ($panel.Current.ClassName -cne 'mmui::UnreadMessageHoverWindow') {
                $panel=$root.FindFirst('Descendants',(Property-Is $ae::ClassNameProperty 'mmui::UnreadMessageHoverWindow'))
            }
            if ($panel -and $panel.Current.ProcessId -eq $processId) {
                foreach ($row in Get-HoverNotices $panel $processId) {
                    if ($notices.Count -lt 32) { $notices.Add($row) }
                }
            } elseif ($root.Current.ClassName -ceq 'QBalloonTip') {
                $caption=[WxWindow]::WindowText($popup)
                $labels=@($root.FindAll('Descendants',(Property-Is $ae::ControlTypeProperty ([Windows.Automation.ControlType]::Text))) |
                    Where-Object { $_.Current.ProcessId -eq $processId -and !$_.Current.IsOffscreen } |
                    ForEach-Object { $_.Current.Name } | Where-Object { $_ -cne $caption } | Select-Object -First 2)
                $notice=Get-BalloonNotice $caption ([string]::Join([string][char]10,$labels)) ([string]$popup.ToInt64())
                if ($notice) { $notices.Add($notice) }
            }
        } catch { continue } # A disappearing toast is normal.
    }
    return @{notifications=$notices.ToArray()}
}
try {
    if ($null -ne $request.typingEvent) {
        try {
            [WxTyping]::Signal=[Threading.EventWaitHandle]::OpenExisting($request.typingEvent,[Security.AccessControl.EventWaitHandleRights]::Synchronize)
        } catch {
            # A missing monitor is not permission to take focus or retry in a loop.
            [WxTyping]::Deferred=$true
            [WxTyping]::ManualReview=$true
        }
        Assert-WechatKeyboardIdle
    }
    if ($request.action -eq 'select') { $value=Select-Grant $request.persona $request.offerSessionSend $request.offerChatRead $request.offerTargetDraft }
    elseif ($request.action -eq 'discover') {
        # A missing window must not start the picker, wake the tray or poll.
        $choices=@(foreach ($candidate in @(Get-Candidates)) {
            $handle=Resolve-Grant $candidate
            if (!$handle -or ![WxWindow]::IsWindowVisible($handle) -or
                [WxWindow]::ClassName($handle) -in 'WeChatLoginWndForPC','mmui::LoginWindow') { continue }
            $candidate.minimized=[WxWindow]::IsIconic($handle)
            $candidate
        })
        $value=@{windows=$choices}
    }
    elseif ($request.action -ceq 'read-visual-chat') { $value=Set-TargetDraft $request }
    elseif ($request.action -ceq 'submit-target-text') { $value=Submit-TargetText $request }
    elseif ($request.action -eq 'fill-target-draft') { $value=Set-TargetDraft $request }
    elseif ($request.action -eq 'fill-draft') {
        if ($request.text -isnot [string] -or [string]::IsNullOrWhiteSpace($request.text) -or $request.text.Length -gt 12000 -or
            $request.text.Contains([char]0) -or $request.background) { throw 'draft-fill' }
        Enter-SendWindow $request.window $false
        $handle=Resolve-Grant $request.window
        if (!$handle) { throw 'gone' }
        $result=[WxWindow+DraftPalette]::Run($handle,$request.window.pid,$request.text)
        if ($result -notin 'paste-requested','canceled') { throw 'draft-fill' }
        $value=@{state=$result}
    }
    elseif ($request.action -eq 'read') { $value=Read-Window $request.window ($request.directory -eq $true) }
    elseif ($request.action -eq 'directory') { $value=Invoke-WindowChat $request }
    elseif ($request.action -eq 'verify-row') {
        Assert-WxTarget $request $false
        Assert-WxSelected $request
        $value=@{verified=$true;recipient=$request.recipient}
    }
    elseif ($request.action -eq 'observe-window') {
        $handle=Resolve-Grant $request.window
        if (!$handle) { throw 'gone' }
        if ($request.window.chatReadVersion -ne 1) { throw 'chat-permission' }
        # Looking for a notification must never activate the window or tray.
        $hidden=![WxWindow]::IsWindowVisible($handle)
        $minimized=[WxWindow]::IsIconic($handle)
        if ($hidden -or $minimized) {
            $probe=Get-HiddenWindowProbe $request.window $handle
            $value=@{verified=$false;windowHidden=$true;notifications=$probe.notifications}
        } else {
            $value=@{verified=$true;wokenFromTray=$false;wokenFromMinimized=$false}
        }
    }
    elseif ($request.action -eq 'wake-window') {
        $handle=Resolve-Grant $request.window
        if (!$handle) { throw 'gone' }
        if ($request.window.chatReadVersion -ne 1) { throw 'chat-permission' }
        $hidden=![WxWindow]::IsWindowVisible($handle)
        $minimized=[WxWindow]::IsIconic($handle)
        if ($hidden -or $minimized) {
            try { Enter-SendWindow $request.window $false } catch {
                if ($_.Exception.Message -eq 'window-in-tray') { throw }
                throw 'chat-foreground'
            }
            $handle=Resolve-Grant $request.window
            if (!$handle -or ![WxWindow]::IsWindowVisible($handle) -or [WxWindow]::IsIconic($handle)) { throw 'chat-foreground' }
        }
        $value=@{verified=$true;leftOpen=$true}
    }
    elseif ($request.action -eq 'park-wechat-window') {
        # Kept for older callers. Hiding here is what closed WeChat after each check.
        $handle=Resolve-Grant $request.window
        if (!$handle) { throw 'gone' }
        $value=@{verified=$true;leftOpen=$true}
    }
    elseif ($request.action -eq 'open-group-chat') {
        $grant=$request.window; $recipient=$request.recipient
        if ($grant.chatReadVersion -ne 1) { throw 'chat-permission' }
        if ($recipient -isnot [string] -or [string]::IsNullOrWhiteSpace($recipient) -or $recipient.Length -gt 100) { throw 'chat-name' }
        Enter-SendWindow $grant $false
        $root=Get-SendRoot $grant
        if ($request.ifCurrent -and !(Test-RecipientTitle $root $grant.pid $request.ifCurrent)) { throw 'chat-changed' }
        $name=Get-ChatRecipient $root $grant.pid $recipient
        if (![string]::Equals($name,$recipient,[StringComparison]::Ordinal)) { throw 'chat-target' }
        $heading=Find-SendElement $root ([Windows.Automation.AutomationElement]::AutomationIdProperty) 'content_view.top_content_view.title_h_view.left_v_view.left_content_v_view.left_ui_.big_title_line_h_view.current_chat_name_label' $grant.pid
        $previous=if ($heading -and $heading.Current.Name -cne $recipient) { $heading.Current.Name }
        Open-SendRecipient $grant $recipient
        $value=@{verified=$true;recipient=$recipient;returnTo=$previous}
    }
    elseif ($request.action -eq 'restore-group-chat') {
        $grant=$request.window; $recipient=$request.recipient; $previous=$request.returnTo
        if ($grant.chatReadVersion -ne 1) { throw 'chat-permission' }
        if ($previous -isnot [string] -or [string]::IsNullOrWhiteSpace($previous) -or $previous.Length -gt 100) { throw 'chat-name' }
        $root=Get-SendRoot $grant
        if ([WxWindow]::GetForegroundWindow() -ne (Resolve-Grant $grant) -or
            !(Test-RecipientTitle $root $grant.pid $recipient)) { throw 'chat-changed' }
        $name=Get-ChatRecipient $root $grant.pid $previous
        if (![string]::Equals($name,$previous,[StringComparison]::Ordinal)) { throw 'chat-target' }
        Open-SendRecipient $grant $previous
        $value=@{verified=$true}
    }
    elseif ($request.action -in 'read-chat','send') { $value=Invoke-WindowChat $request }
    else { throw 'unknown' }
    @{ok=$true;value=$value} | ConvertTo-Json -Depth 5 -Compress
} catch {
    if ($null -ne $request.typingEvent -and [WxTyping]::Deferred) {
        $deferred=@{typingDeferred=$true;notSent=$true}
        if ([WxTyping]::ManualReview) { $deferred.manualReview=$true }
        @{ok=$true;value=$deferred} | ConvertTo-Json -Compress
        return
    }
    $message=switch ($_.Exception.Message) {
        'no-window' { '等待微信主窗口超时，请从任务栏或系统托盘打开微信聊天列表后重新连接' }
        'denied' { '已取消本机微信窗口授权' }
        'timeout' { '等待本机微信窗口授权超时，请重新点击连接' }
        'hidden' { '无法在当前桌面显示授权窗口，请在微信所在的桌面启动本机助手后重试' }
        'gone' { '微信窗口已关闭或更换，请重新选择窗口' }
        'chat-permission' { '请重新连接 Windows 微信并勾选「允许读取指定会话的可见消息」' }
        'chat-name' { '请输入微信会话的完整名称，或至少两个字符的唯一名称后缀' }
        'chat-ambiguous' { '当前可见的多个微信会话符合此名称，请核对完整名称后重试' }
        'chat-target' { '无法精确确认指定会话，请在已授权的微信主窗口打开该会话并使用完整名称重试' }
        'chat-row-changed' { '微信会话位置或标识已变化，请同步全部会话后重新选择。' }
        'scan-user' { '定位会话时检测到键鼠操作。请暂停操作微信，再点「读取可见消息」。' }
        'scan-order' { '定位时微信会话顺序变化，请重新同步全部会话。' }
        'scan-timeout' { '定位微信会话超时，请打开目标会话后重试。' }
        'chat-foreground' { 'Windows 未能自动打开已授权的微信窗口，未读取聊天正文。请确认电脑已解锁、微信仍登录，然后重试。' }
        'chat-changed' { '微信的聊天标题或消息列表已变化，本次没有返回聊天文字。请打开目标会话后重试' }
        'chat-list' { '微信窗口未提供可确认的聊天消息列表，请在已授权窗口中打开目标会话后重试' }
        'window-in-tray' { '未能从系统托盘恢复原微信窗口。请确认托盘中的微信图标可用。本次未执行收发。' }
        'send-denied' { '已取消本条微信消息的发送' }
        'draft-fill' { '请在微信中核对草稿，未执行发送' }
        'draft-target' { '未能核对微信会话。请刷新会话列表，或选择手动填入。' }
        'draft-busy' { '微信已有草稿或无法确认空输入框，请在微信中检查。' }
        'send-timeout' { '本条微信消息的本机确认已超时，未发送' }
        'send-invalid' { '收件人或正文无效，未发送' }
        'send-target' {
            if ($request.action -eq 'read-chat') { '请在已授权的微信主窗口重新打开指定会话' }
            else { '微信窗口已打开，但当前会话列表或聊天标题未能确认收件人。未发送。' }
        }
        'search-reopen-hit' { '微信已找到联系人，但确认后无法重新打开搜索列表。本次未点击发送。' }
        'search-result-hit' { '微信已找到联系人，但无法安全打开该搜索条目。本次未点击发送。' }
        'send-editor' { '微信未提供可安全填写及回读的聊天输入框，未发送' }
        'send-draft' { '微信输入框有不同的草稿，已保留，未发送' }
        'send-button' { '微信未提供可核对的发送按钮，未发送' }
        'send-hit' { '微信窗口或目标控件未在前台完整显示，请移开遮挡并核对聊天窗口。未点击发送' }
        'send-foreground' { 'Windows 未将已授权的微信窗口切到前台。请打开微信主窗口：下次发起发送时，保持它在前台或点击任务栏中闪动的微信图标。本次未点击发送。' }
        'send-transcript' { '微信未提供可核对回执的消息列表，未发送' }
        'send-review' { '微信目标或草稿发生变化，未点击发送，请检查微信输入框' }
        'send-unverified' { '已尝试发送一次，微信未能确认结果。请在该联系人聊天中核对后再决定是否重发' }
        default { 'Windows 未能读取该微信窗口，请在本机显示微信主窗口后重试' }
    }
    if ($request.action -ceq 'submit-target-text' -and $_.Exception.Message -in
        'draft-target','draft-fill','draft-busy','send-draft','send-review','send-hit','send-foreground','window-in-tray') {
        @{ok=$true;value=@{state='blocked';error=$message}} | ConvertTo-Json -Compress
    } else { @{ok=$false;error=$message} | ConvertTo-Json -Compress }
} finally {
    if ($null -ne $request.typingEvent -and [WxTyping]::Signal) { [WxTyping]::Signal.Dispose() }
}
`;
