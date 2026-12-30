// Static Windows helper resource; concatenated in wechatWindowScript without editing its contents.
export const wechatWindowNative = String.raw`param($request)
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
    public uint? ExpectedInput;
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
      if (ExpectedInput.HasValue && (front!=target || ExpectedInput.Value!=now)) return stopped=true;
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
  public static string InboxCaptureError;
  public static bool InboxNeedsForeground;
  static bool VisibleInboxClient(IntPtr h,int pid,Rect r,Point origin,bool profile) {
    if(WindowProcess(GetForegroundWindow())!=pid || WindowProcess(h)!=pid ||
        !IsWindowVisible(h) || IsIconic(h))return false;
    Point p=new Point();
    if(!ClientToScreen(h,ref p) || p.X!=origin.X || p.Y!=origin.Y)return false;
    // Keepwork's click-through desktop pet can have a transparent full-screen
    // surface. Its bounding box alone cannot establish occlusion. Check the
    // actual hit targets. All pixels are still read from GetDC(h), never the
    // screen, so even an intervening overlay cannot supply another app's text.
    // The Qt profile has a transparent shadow. Its outer pixels hit the
    // main window. Check the card interior, never capture the desktop.
    int inset=profile ? (int)Math.Ceiling(32*GetDpiForWindow(h)/96.0) : 12;
    if(profile && (r.Right<inset*3 || r.Bottom<inset*3))return false;
    int end=profile ? inset : 8;
    int step=profile ? 24 : 32;
    for(int y=inset;y<r.Bottom-end;y+=step)for(int x=inset;x<r.Right-end;x+=step) {
      var hit=WindowFromPhysicalPoint(new Point{ X=p.X+x, Y=p.Y+y });
      if(hit==IntPtr.Zero || GetAncestor(hit,2)!=h || WindowProcess(hit)!=pid)return false;
    }
    return true;
  }
  public static bool InboxHasContent(Bitmap b) {
    var first=b.GetPixel(0,0);
    for(int y=4;y<b.Height;y+=13)for(int x=4;x<b.Width;x+=13)
      if(!Similar(first,b.GetPixel(x,y)))return true;
    return false;
  }
  // OCR inbox reads only the selected, signed client's own surface. Coordinates
  // retained between calls are always logical client pixels at 96 DPI.
  public static Bitmap InboxBitmap(IntPtr h,int pid,bool popup=false,bool profile=false) {
    InboxNeedsForeground=false;
    InboxCaptureError="ocr-window-state";
    if(!IsWindowVisible(h) || IsIconic(h) || WindowProcess(h)!=pid || (!popup && !OwnsMainHandle(h,pid)))return null;
    var previous=SetThreadDpiAwarenessContext(GetWindowDpiAwarenessContext(h));
    try {
      uint affinity;
      if(GetWindowDisplayAffinity(h,out affinity) && affinity!=0){InboxCaptureError="ocr-protected";return null;}
      Rect r; double scale=GetDpiForWindow(h)/96.0;
      InboxCaptureError="ocr-size";
      if(scale<1 || scale>3 || !GetClientRect(h,out r) || r.Right<(popup?125:600)*scale ||
          r.Bottom<(popup?60:350)*scale || (long)r.Right*r.Bottom>20000000)return null;
      Point origin=new Point();
      if(!ClientToScreen(h,ref origin))return null;
      InboxCaptureError="ocr-capture";
      // Qt can ignore PW_RENDERFULLCONTENT, or return success without painting.
      // Try client-only repaint, then the visible client's own DC. Never use
      // desktop capture or a DC belonging to a different process.
      foreach(uint flags in new uint[]{3,1,0})
      using(var raw=new Bitmap(r.Right,r.Bottom,PixelFormat.Format32bppRgb)) {
        if(flags==0 && !VisibleInboxClient(h,pid,r,origin,popup && profile)) {
          Thread.Sleep(180);
          if(!VisibleInboxClient(h,pid,r,origin,popup && profile)){InboxCaptureError="ocr-covered";return null;}
        }
        using(var graphics=Graphics.FromImage(raw)) {
          var dc=graphics.GetHdc();
          try {
            if(flags!=0) {
              if(!PrintWindow(h,dc,flags))continue;
            } else {
              var src=GetDC(h);
              if(src==IntPtr.Zero)return null;
              try { if(!BitBlt(dc,0,0,r.Right,r.Bottom,src,0,0,0x00cc0020))return null; }
              finally { ReleaseDC(h,src); }
            }
          } finally { graphics.ReleaseHdc(dc); }
        }
        Rect after;
        if(!IsWindowVisible(h) || IsIconic(h) || WindowProcess(h)!=pid || !GetClientRect(h,out after) ||
            after.Right!=r.Right || after.Bottom!=r.Bottom || GetDpiForWindow(h)/96.0!=scale ||
            (!popup && !OwnsMainHandle(h,pid)) || (flags==0 && !VisibleInboxClient(h,pid,r,origin,popup && profile)))return null;
        if(!InboxHasContent(raw))continue;
        InboxNeedsForeground=flags==0;
        InboxCaptureError=null;
        return new Bitmap(raw,(int)(r.Right/scale),(int)(r.Bottom/scale));
      }
      return null;
    } finally { if(previous!=IntPtr.Zero)SetThreadDpiAwarenessContext(previous); }
  }
  public static bool InboxWheel(IntPtr h,int pid,int x,int y,int units) {
    if(!OwnsMainHandle(h,pid) || !IsWindowVisible(h) || IsIconic(h) || WxTyping.Blocked())return false;
    var previous=SetThreadDpiAwarenessContext(GetWindowDpiAwarenessContext(h));
    try {
      double scale=GetDpiForWindow(h)/96.0;
      var p=new Point{X=(int)(x*scale),Y=(int)(y*scale)};
      return ClientToScreen(h,ref p) && WheelList(h,p.X,p.Y,units);
    } finally { if(previous!=IntPtr.Zero)SetThreadDpiAwarenessContext(previous); }
  }
  // WeChat 4.2 can acknowledge WM_MOUSEWHEEL without scrolling. For a visible
  // client which already requires focus, issue one bounded wheel event, never a click.
  // Recheck the client point before dispatch and yield to a moving pointer.
  public static bool InboxInputRejected;
  public static bool VisibleInboxWheel(IntPtr h,int pid,int x,int y,int units,uint serial) {
    InboxInputRejected=false;
    Point p,previous,current,check;
    if((units!=-120 && units!=120) || !DraftPoint(h,pid,x,y,out p) ||
       !GetPhysicalCursorPos(out previous) || !Uninterrupted(h,pid,serial) ||
       WxTyping.Blocked() || !SetPhysicalCursorPos(p.X,p.Y))return false;
    try {
      if(!GetPhysicalCursorPos(out current) || current.X!=p.X || current.Y!=p.Y ||
         !DraftPoint(h,pid,x,y,out check) || check.X!=p.X || check.Y!=p.Y ||
         !Uninterrupted(h,pid,serial) || WxTyping.Blocked())return false;
      var wheel=new Input{data=new InputData{mouse=new MouseInput{flags=0x0800u,data=unchecked((uint)-units)}}};
      InboxInputRejected=SendInput(1,new[]{wheel},Marshal.SizeOf(typeof(Input)))!=1;
      return !InboxInputRejected;
    } finally {
      if(GetPhysicalCursorPos(out current) && current.X==p.X && current.Y==p.Y)
        SetPhysicalCursorPos(previous.X,previous.Y);
    }
  }
  // Never send a keystroke to a chat to drive search. Insert only printable
  // characters into the verified search field. No Enter and no clipboard.
  public static bool SearchText(IntPtr h,int pid,string query,uint tick) {
    if(!Uninterrupted(h,pid,tick) || query.Length==0 || query.Length>200)return false;
    var keys=new List<Input>();
    foreach(char c in query) {
      if(char.IsControl(c))return false;
      foreach(uint flags in new uint[]{4,6})
        keys.Add(new Input{type=1,data=new InputData{key=new KeyInput{scan=c,flags=flags}}});
    }
    return Uninterrupted(h,pid,tick) && SendInput((uint)keys.Count,keys.ToArray(),Marshal.SizeOf(typeof(Input)))==keys.Count;
  }
  public static bool CloseInboxPopup(IntPtr h,int pid,uint tick) {
    if(!SearchHasForeground(h,pid) || InputTick()!=tick || WxTyping.Blocked() || !DraftPalette.Quiet())return false;
    return SendInput(2,new[]{Key(27,false),Key(27,true)},Marshal.SizeOf(typeof(Input)))==2;
  }
  public static IntPtr InboxPopup(IntPtr main,int pid,bool search) {
    if(!OwnsMainHandle(main,pid))return IntPtr.Zero;
    IntPtr match=IntPtr.Zero;
    Rect origin;
    if(!GetWindowRect(main,out origin))return match;
    double dpi=GetDpiForWindow(main)/96.0;
    EnumWindows(delegate(IntPtr h,IntPtr data) {
      if(h==main || WindowProcess(h)!=pid || !IsWindowVisible(h) || IsIconic(h))return true;
      Rect r;
      if(!GetWindowRect(h,out r) || r.Left<origin.Left-40*dpi || r.Left>origin.Left+140*dpi ||
          r.Top<origin.Top-60*dpi || r.Top>origin.Top+160*dpi || r.Right-r.Left>640*dpi ||
          r.Right-r.Left<150*dpi || r.Bottom-r.Top<90*dpi)return true;
      bool ownCard=!search && Math.Abs((r.Left-origin.Left)/dpi-33)<10 && Math.Abs((r.Top-origin.Top)/dpi-19)<18 &&
        Math.Abs((r.Right-r.Left)/dpi-328)<12 && Math.Abs((r.Bottom-r.Top)/dpi-320)<26;
      if(!ownCard && GetAncestor(h,3)!=main && !System.Text.RegularExpressions.Regex.IsMatch(ClassName(h),
          @"^(Qt\d+QWindow(Tool|Popup)|mmui::(Profile|Contact|User|Search))"))return true;
      if(search && !IsSearchWindow(h,main,pid))return true;
      if(match!=IntPtr.Zero){match=IntPtr.Zero;return false;}
      match=h;return true;
    },IntPtr.Zero);
    return match;
  }
  public static bool OpenInboxSearchResult(IntPtr h,int pid,IntPtr popup,int x,int y,uint serial) {
    if(h==popup)return FocusDraft(h,pid,serial,x,y);
    if(!SearchHasForeground(h,pid) || InboxPopup(h,pid,true)!=popup || InputTick()!=serial)return false;
    var previous=SetThreadDpiAwarenessContext(new IntPtr(-4));
    try {
      double scale=GetDpiForWindow(popup)/96.0;
      var p=new Point{X=(int)(x*scale),Y=(int)(y*scale)};
      return ClientToScreen(popup,ref p) && GetAncestor(WindowFromPhysicalPoint(p),2)==popup &&
        serial==InputTick() && ClickVerifiedClient(h,pid,p.X,p.Y,true)==1;
    } finally {if(previous!=IntPtr.Zero)SetThreadDpiAwarenessContext(previous);}
  }
  // The Windows 4.2 sidebar has moved the avatar down by about 15 logical
  // pixels. Locate its vertical extent before sampling or clicking. Never
  // search down into the chat / contacts buttons or guess a missing avatar.
  public static int OwnAvatarY(Bitmap b) {
    if(b==null || b.Width<600 || b.Height<350)return 0;
    int first=-1,last=-1;
    for(int y=23;y<=84;y++) {
      int ink=0;
      var bg=b.GetPixel(7,y);
      for(int x=20;x<=42;x+=2)if(!Similar(bg,b.GetPixel(x,y)))ink++;
      if(ink<5)continue;
      if(first<0)first=y;
      last=y;
    }
    int center=(first+last+1)/2;
    if(last-first<26 || last-first>41 || center<41 || center>65)return 0;
    int interior=0;
    for(int y=center-10;y<center+10;y+=2)for(int x=22;x<42;x+=2)
      if(!Similar(b.GetPixel(7,y),b.GetPixel(x,y)))interior++;
    return interior>=45 ? center : 0;
  }
  public static string OwnAvatar(Bitmap b) {
    int y=OwnAvatarY(b);
    return y==0 ? null : Fingerprint(b,new Rectangle(22,y-10,20,20));
  }
  public static int InboxEdge(Bitmap b) {
    if(b==null || b.Width<600 || b.Height<350)return 0;
    var panel=b.GetPixel(66,74);
    if(Similar(panel,b.GetPixel(55,74)) || !Similar(panel,b.GetPixel(66,40)) ||
       Similar(panel,b.GetPixel(135,48)) || !Similar(panel,b.GetPixel(135,72)))return 0;
    int edge=70;
    while(edge<b.Width && Similar(panel,b.GetPixel(edge,74)))edge++;
    // With no open conversation the right pane can share the list color.
    // In that case require a continuous vertical separator at the same x.
    return edge>=230 && b.Width-edge>=310 &&
      (!Similar(panel,b.GetPixel(edge+3,38)) ||
        (!Similar(panel,b.GetPixel(edge,40)) && !Similar(panel,b.GetPixel(edge,60)))) &&
      Similar(panel,b.GetPixel(edge-6,55)) && !Similar(panel,b.GetPixel(edge-65,48)) ? edge : 0;
  }
  public sealed class InboxRow {
    public int X,Y;
    public string Anchor;
    public bool Selected,Unread,Pinned;
  }
  // Anchor each row on the avatar run instead of rounding scroll offsets to
  // multiples of 65. Partial rows reappear in full on the overlapping page.
  public static List<InboxRow> InboxRows(Bitmap b,int left,int top,int edge,bool search=false) {
    var result=new List<InboxRow>();
    if(b==null || left<0 || edge-left<125 || edge>b.Width)return result;
    int first=0,gap=0,cx=left+28;
    var header=b.GetPixel(left+3,Math.Max(0,top-6));
    for(int y=top;y<b.Height;y++) {
      int ink=0;
      var bg=b.GetPixel(left+3,y);
      for(int x=cx-12;x<cx+12;x+=2)if(!Similar(bg,b.GetPixel(x,y)))ink++;
      if(ink>=5){if(first==0)first=y;gap=0;continue;}
      if(first==0 || ++gap<3)continue;
      int height=y-gap+1-first,cy=first+height/2;
      first=gap=0;
      if(height<(search?23:27) || height>51 || cy<top+(search?16:25) || cy+22>=b.Height)continue;
      bg=b.GetPixel(left+3,cy);
      bool selected=Highlight(bg) && Highlight(b.GetPixel(edge-10,cy));
      int red=0;
      for(int x=cx+11;x<cx+33;x++)for(int yy=cy-27;yy<cy-7;yy++){
        if(yy<top || (x<cx+19 && yy>cy-19))continue;
        var c=b.GetPixel(x,yy);
        if(c.R>190 && c.R-c.G>100 && c.R-c.B>80)red++;
      }
      result.Add(new InboxRow{X=cx,Y=cy,Anchor=Fingerprint(b,new Rectangle(cx-11,cy-11,22,22)),
        Selected=selected,Unread=red>24,Pinned=!selected && bg.R+4<header.R && Similar(bg,b.GetPixel(edge-10,cy))});
    }
    return result;
  }
  public static Bitmap InboxCrop(Bitmap image,int x,int y,int width,int height,int zoom=2) {
    if(image==null || x<0 || y<0 || width<1 || height<1 || x+width>image.Width || y+height>image.Height)return null;
    using(var part=image.Clone(new Rectangle(x,y,width,height),PixelFormat.Format32bppRgb))
      return new Bitmap(part,width*zoom,height*zoom);
  }
  public static string InboxStamp(Bitmap image,int x,int y,int width,int height) {
    return Fingerprint(image,new Rectangle(x,y,width,height));
  }
  public static string InboxKey(string name,string avatar) {
    using(var digest=System.Security.Cryptography.SHA256.Create())
      return "ocr-"+BitConverter.ToString(digest.ComputeHash(Encoding.UTF8.GetBytes(name+"\0"+avatar))).Replace("-","");
  }
  public static DraftFrame InspectInbox(Bitmap b,string anchor,bool title,bool history,bool readOnly=false,bool capture=false) {
    if(b==null)return null;
    int edge=InboxEdge(b);
    if(edge==0)return null;
    var frame=new DraftFrame{ChatLeft=edge};
    foreach(var row in InboxRows(b,62,80,edge)) {
      if(!row.Selected || row.Anchor!=anchor)continue;
      if(frame.Selected)return null;
      frame.Selected=true;frame.RowY=row.Y;
    }
    if(!frame.Selected)return null;
    frame.AccountAvatar=OwnAvatar(b);
    FillDraft(b,frame,title,history,readOnly);
    if(capture && readOnly && frame.ChatStamp!=null)frame.Strip=new InboxStrip(b,frame);
    return frame;
  }
  // Preserve only a losslessly round-trippable plain-text clipboard. Do not
  // touch later copies, rich clipboard data, or a different app's selection.
  public sealed class InboxClipboard {
    string original;
    uint sequence;
    public static InboxClipboard Capture() {
      try {
        var current=GetClipboardSequenceNumber();
        var data=System.Windows.Forms.Clipboard.GetDataObject();
        if(data==null || !data.GetDataPresent("UnicodeText",false))return null;
        foreach(var format in data.GetFormats(false))
          if(format!="UnicodeText" && format!="Text" && format!="OEMText" && format!="Locale" && format!="System.String")return null;
        var text=data.GetData("UnicodeText",false) as string;
        if(String.IsNullOrEmpty(text) || text.Length>1048576 || GetClipboardSequenceNumber()!=current)return null;
        return new InboxClipboard{original=text,sequence=current};
      } catch {return null;}
    }
    public void Restore(int pid,string sent,uint tick) {
      try {
        uint now=GetClipboardSequenceNumber();
        if(now==sequence || tick!=InputTick())return;
        int owner=WindowProcess(GetClipboardOwner());
        if(owner!=pid && owner!=System.Diagnostics.Process.GetCurrentProcess().Id)return;
        var text=System.Windows.Forms.Clipboard.GetText(System.Windows.Forms.TextDataFormat.UnicodeText);
        if(!String.Equals(text.Replace("\r\n","\n"),sent.Replace("\r\n","\n"),StringComparison.Ordinal) ||
            tick!=InputTick() || now!=GetClipboardSequenceNumber())return;
        System.Windows.Forms.Clipboard.SetText(original,System.Windows.Forms.TextDataFormat.UnicodeText);
      } catch { } finally {original=null;}
    }
  }
  public static uint LastInteraction() { return InputTick(); }
  public sealed class DraftFrame {
    public InboxStrip Strip;
    public bool Selected,Empty,SendReady;
    public int RowY,EditorX,EditorY,SendX,SendY;
    public string AccountAvatar;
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
  // Only the verified transcript rectangle, never the sidebar or the editor.
  // Row signatures establish a vertical displacement even when a tall bubble
  // is clipped in both viewports. Uniform rows are not matching evidence.
  public sealed class InboxStrip {
    public readonly int Width,Height;
    public readonly int[] Pixels;
    readonly uint[] lines;
    public InboxStrip(Bitmap b,DraftFrame f) {
      Width=b.Width-f.ChatLeft;
      Height=f.EditorTop-82;
      Pixels=new int[Width*Height];
      lines=new uint[Height];
      var data=b.LockBits(new Rectangle(f.ChatLeft,82,Width,Height),ImageLockMode.ReadOnly,PixelFormat.Format32bppRgb);
      try {
        for(int y=0;y<Height;y++) {
          int start=y*Width;
          Marshal.Copy(IntPtr.Add(data.Scan0,y*data.Stride),Pixels,start,Width);
          int ink=0, bg=(Pixels[start+8]>>8)&255;
          uint hash=2166136261u;
          for(int x=14;x<Width-16;x+=3) {
            int c=Pixels[start+x]&0xffffff;
            if(Math.Abs(((c>>8)&255)-bg)>30)ink++;
            hash=unchecked((hash^(uint)c)*16777619u);
          }
          if(ink>=3)lines[y]=hash;
        }
      } finally { b.UnlockBits(data); }
    }
    public int OffsetTo(InboxStrip older) {
      if(older==null || older.Width!=Width || older.Height!=Height)return -1;
      int found=-1,first=-1,best=0,second=0;
      for(int shift=0;shift<=Height-Math.Max(64,Height/4);shift++) {
        int valid=0,match=0;
        for(int y=6;y<Height-shift-7;y++) {
          uint a=lines[y],b=older.lines[y+shift];
          if(a==0 && b==0)continue;
          valid++;
          if(a!=0 && a==b)match++;
        }
        if(match<16 || match*4<valid*3)continue;
        // Edges of a flat-colored avatar can also match one pixel to
        // either side. Require a distinct peak, reject separated peaks.
        if(first<0)first=shift;
        if(shift-first>6)return -1;
        int score=match*1000/valid;
        if(score>best){second=best;best=score;found=shift;}
        else if(score>second)second=score;
      }
      return best-second>=30 ? found : -1;
    }
  }
  // Keep one viewport plus only the new rows of each overlap. Decode once
  // after restoring WeChat. No copies are persisted, even on interruption.
  public sealed class InboxTranscript {
    InboxStrip last;
    readonly List<int[]> strips=new List<int[]>();
    public int Height;
    public InboxTranscript(InboxStrip latest) {
      last=latest;
      Height=latest.Height;
      strips.Add(latest.Pixels);
    }
    public int Add(InboxStrip older) {
      int dy=last.OffsetTo(older);
      if(dy<=0)return dy;
      if((long)(Height+dy)*last.Width>24000000 || Height+dy>30000)return -1;
      var rows=new int[dy*last.Width];
      Array.Copy(older.Pixels,rows,rows.Length);
      // Splice inside the verified overlap, away from the viewport edge.
      int inset=Math.Min(16,dy)*last.Width;
      var prior=strips[strips.Count-1];
      Array.Copy(older.Pixels,rows.Length,prior,0,Math.Min(inset,prior.Length));
      strips.Add(rows);
      Height+=dy;
      last=older;
      return dy;
    }
    public DraftFrame Segment(bool countOnly) {
      var frame=new DraftFrame{ChatLeft=0,EditorTop=Height+82,AccountAvatar="verified"};
      using(var b=new Bitmap(last.Width,Height+82,PixelFormat.Format32bppRgb)) {
        var data=b.LockBits(new Rectangle(0,82,last.Width,Height),ImageLockMode.WriteOnly,PixelFormat.Format32bppRgb);
        try {
          if(data.Stride!=last.Width*4)throw new InvalidOperationException();
          int offset=0;
          for(int i=strips.Count-1;i>=0;i--) {
            Marshal.Copy(strips[i],0,IntPtr.Add(data.Scan0,offset),strips[i].Length);
            offset+=strips[i].Length*4;
          }
        } finally { b.UnlockBits(data); }
        ChatRegions(b,frame,true,countOnly);
      }
      return frame;
    }
  }
  public sealed class ChatBubble {
    public string Direction,Id;
    public Bitmap Image,SenderImage;
    public int Top,Bottom,Left;
    public bool Failed;
  }
  // A group sender sits above the white bubble. Media with a visible avatar
  // but no text bubble is represented by a placeholder, never OCR of a photo.
  static void InboxMessageDetails(Bitmap b,DraftFrame frame,bool countOnly) {
    int edge=frame.ChatLeft,w=b.Width,end=frame.EditorTop;
    foreach(bool outgoing in new[]{false,true}) {
      int x=outgoing?w-58:edge+22;
      int first=0,gap=0;
      for(int y=82;y<end;y++) {
        int ink=0;
        var bg=b.GetPixel(edge+7,y);
        for(int j=x;j<x+28;j+=2)if(!Similar(bg,b.GetPixel(j,y)))ink++;
        if(ink>5){if(first==0)first=y;gap=0;continue;}
        if(first==0 || ++gap<3)continue;
        int at=first,height=y-gap+1-first;
        first=gap=0;
        if(at<=82 || height<26 || height>46 || at+40>=end)continue;
        var avatar=Fingerprint(b,new Rectangle(x+3,at+5,20,20));
        var item=frame.Bubbles.Find(delegate(ChatBubble c) {
          return c.Direction==(outgoing?"out":"in") && c.Top>=at-6 && c.Top<=at+26;
        });
        if(item!=null) {
          item.Id=avatar+"/"+item.Id;
          if(!countOnly && !outgoing && item.Top-at>=13)
            item.SenderImage=InboxCrop(b,edge+67,at-1,Math.Min(260,w-edge-155),item.Top-at,2);
          if(outgoing) {
            int red=0;
            for(int j=Math.Max(edge+55,item.Left-34);j<item.Left-2;j++)
              for(int yy=item.Top;yy<item.Bottom;yy++){
                var color=b.GetPixel(j,yy);
                if(color.R>185 && color.R-color.G>95 && color.R-color.B>80)red++;
              }
            item.Failed=red>=20;
          }
          continue;
        }
        int left=outgoing?w-124:edge+70,marks=0;
        for(int i=left;i<left+44;i+=2)for(int j=at+10;j<at+38;j+=2)
          if(!Similar(bg,b.GetPixel(i,j)))marks++;
        if(marks>32) frame.Bubbles.Add(new ChatBubble{Top=at,Bottom=at+height,
          Id=avatar+"/"+Fingerprint(b,new Rectangle(left,at+10,44,28)),Direction=outgoing?"out":"in"});
      }
    }
  }
  static bool Paper(Color c,bool outgoing,bool gray=false) {
    if(outgoing)return c.G>=235 && c.R>=128 && c.R<=185 && c.B>=120 && c.B<=185;
    if(gray)return c.R>=228 && c.R<=243 && Math.Abs(c.G-c.R)<=4 && Math.Abs(c.B-c.R)<=5;
    return c.R>=254 && c.G>=254 && c.B>=254;
  }
  // Identify full, avatar-aligned text bubbles, not arbitrary text from the
  // window. Require the bottom bubble to sit just above the editor for replies.
  public static void ChatRegions(Bitmap b,DraftFrame frame,bool readOnly=false,bool countOnly=false) {
    int edge=frame.ChatLeft,w=b.Width,end=frame.EditorTop;
    frame.Bubbles=new List<ChatBubble>();
    if(end<160)return;
    foreach(bool outgoing in new[]{false,true}) {
      int x=outgoing?w-(readOnly?83:80):edge+72, step=outgoing?-1:1;
      bool gray=!outgoing && frame.AccountAvatar!=null && b.GetPixel(edge+7,90).R>=248;
      for(int y=82;y<end-26;y++) {
        if(!Paper(b.GetPixel(x,y),outgoing,gray))continue;
        int top=y;
        while(y<end && Paper(b.GetPixel(x,y),outgoing,gray))y++;
        int height=y-top;
        if(top==82 || height<30 || height>280 || y>=end-3)continue;
        int avatar=outgoing?w-58:edge+22, contrast=0;
        for(int yy=top+4;yy<top+30;yy+=4)
          for(int xx=avatar;xx<avatar+28;xx+=4)
            if(!Similar(b.GetPixel(xx,yy),b.GetPixel(edge+7,top+10)))contrast++;
        if(contrast<12)continue;
        int width=0;
        while(width<w-edge-145 && Paper(b.GetPixel(x+step*width,top+6),outgoing,gray))width++;
        if(width<19 || width>=w-edge-145)continue;
        int left=outgoing?x-width+1:x;
        var area=new Rectangle(left,top+4,width,height-8);
        if(countOnly) {
          frame.Bubbles.Add(new ChatBubble{Top=top,Bottom=y,Left=left,Direction=outgoing?"out":"in"});
          continue;
        }
        var item=new ChatBubble{Top=top,Bottom=y,Left=left,Direction=outgoing?"out":"in",Id=Fingerprint(b,area)};
        using(var part=b.Clone(area,PixelFormat.Format32bppRgb)){
          // Colorful cards, stickers and images are not reliable text evidence.
          int colors=0,background=0,ink=0,samples=0;
          for(int i=0;i<width;i+=2)for(int j=0;j<area.Height;j+=2){
            var c=part.GetPixel(i,j);
            samples++;
            if(Paper(c,outgoing,gray))background++;
            else if(c.R>c.G+28 || c.B>c.G+28)colors++;
            else if(c.R<125 && c.G<125 && c.B<125)ink++;
          }
          // One inline emoji is enough to exceed the old eight-pixel cutoff.
          // Require neutral lettering on predominantly uniform bubble paper.
          // Never use this looser classification to confirm a send receipt.
          bool mixedText=readOnly && background*2>samples && colors*4<samples && ink>=8;
          if(colors<8 || mixedText){
            double zoom=Math.Min(3,2400.0/width);
            item.Image=new Bitmap(part,(int)(width*zoom),(int)(area.Height*zoom));
          }
        }
        frame.Bubbles.Add(item);
      }
    }
    if(frame.AccountAvatar!=null)InboxMessageDetails(b,frame,countOnly);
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
    return FillDraft(b,frame,title,history);
  }
  // Reading only needs a verified boundary, independent of send-button state.
  // Require the full top rule of the rounded editor and the bottom toolbar.
  static int TranscriptBoundary(Bitmap b,int edge) {
    int w=b.Width,h=b.Height,icons=0;
    var bg=b.GetPixel(edge+16,h-66);
    if(bg.R<225 || !Similar(bg,b.GetPixel(w-20,h-66)))return 0;
    for(int y=h-49;y<h-20;y++)for(int x=edge+18;x<edge+150;x++)
      if(b.GetPixel(x,y).G<bg.G-40)icons++;
    if(icons<65)return 0;
    for(int y=h-110;y>Math.Max(160,h-420);y--) {
      var rule=b.GetPixel(edge+25,y);
      if(rule.G<195 || rule.G>bg.G-5 || Math.Abs(rule.R-rule.G)>7)continue;
      int x=edge+25;
      for(;x<w-25;x+=7)if(!Similar(rule,b.GetPixel(x,y)) || !Similar(bg,b.GetPixel(x,y+4)))break;
      if(x>=w-25)return y;
    }
    return 0;
  }
  static DraftFrame FillDraft(Bitmap b,DraftFrame frame,bool title,bool history,bool readOnly=false) {
    int w=b.Width,h=b.Height,edge=frame.ChatLeft;
    var area=new Rectangle(edge+10,38,Math.Min(600,w-edge-150),31);
    frame.Heading=Fingerprint(b,area);
    frame.Empty=EmptyEditor(b,edge,frame);
    if(readOnly && frame.EditorTop==0)frame.EditorTop=TranscriptBoundary(b,edge);
    if(frame.EditorTop>160){
      frame.ChatStamp=Fingerprint(b,new Rectangle(edge+8,82,w-edge-24,frame.EditorTop-82));
      if(history)ChatRegions(b,frame,readOnly);
    }
    frame.EditorX=(edge+w)/2;frame.EditorY=h-78;
    if(title)frame.Title=DraftTitle(b,area);
    return frame;
  }
  public static DraftFrame DraftLayout(IntPtr h,int pid,string anchor,bool title,bool history=false,bool readOnly=false,bool capture=false) {
    if(!OwnsMainHandle(h,pid) || !IsWindowVisible(h) || IsIconic(h))return null;
    if(anchor!=null && anchor.StartsWith("ocr:",StringComparison.Ordinal)) {
      using(var captured=InboxBitmap(h,pid))return InspectInbox(captured,anchor.Substring(4),title,history,readOnly,capture);
    }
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
  // Qt may decline synchronous mouse messages even when its client is
  // visible. Use one foreground click for navigation, scoped to this HWND.
  // This does not dispatch a send or retry a previous click.
  public static bool FocusInbox(IntPtr h,int pid,uint serial,int x,int y) {
    InboxInputRejected=false;
    Point p;
    return DraftPoint(h,pid,x,y,out p) && Uninterrupted(h,pid,serial) &&
      ClickPhysical(h,pid,p.X,p.Y,false,h)==1;
  }
  public static bool PasteDraft(IntPtr h,int pid,uint serial,string text,string anchor,DraftFrame expected) {
    if(!Uninterrupted(h,pid,serial))return false;
    var check=DraftLayout(h,pid,anchor,false);
    Point p;
    if(check==null || !check.Selected || !check.Empty || check.Heading!=expected.Heading || check.ChatStamp!=expected.ChatStamp ||
        check.AccountAvatar!=expected.AccountAvatar ||
        check.EditorX!=expected.EditorX || check.EditorY!=expected.EditorY ||
        !DraftPoint(h,pid,check.EditorX,check.EditorY,out p) || !Uninterrupted(h,pid,serial))return false;
    return DraftPalette.Paste(text,delegate {return Uninterrupted(h,pid,serial) && HitMatches(h,pid,p,WindowFromPhysicalPoint(p),false);})=="paste-requested";
  }
  [DllImport("user32.dll")] static extern IntPtr GetClipboardOwner();
  static bool SameEditor(DraftFrame a,DraftFrame b) {
    return b!=null && b.Selected && b.SendReady && a.Heading==b.Heading && a.ChatStamp==b.ChatStamp && a.AccountAvatar==b.AccountAvatar &&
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
  // Direction-only reads never export pixels. The optional photo array is
  // allocated only for an explicitly authorized directory media read.
  public static string[] HistoryBubbleDirections(IntPtr main,int[] rows) {
    return HistoryBubbleSlots(main,rows,null);
  }
  public static string[] HistoryBubbleSlots(IntPtr main,int[] rows,string[] photos) {
    return CaptureAvatarSlots(main,rows,photos,false);
  }
  public static string[] SessionAvatarSlots(IntPtr main,int[] rows) {
    if(rows==null || rows.Length>512 || rows.Length%4!=0)return null;
    var photos=new string[rows.Length/4];
    return CaptureAvatarSlots(main,rows,photos,true)==null?null:photos;
  }
  static bool PrintClientMask(IntPtr main,Bitmap bitmap,Region mask,uint flags) {
    using (var graphics=Graphics.FromImage(bitmap)) {
      graphics.Clear(Color.Magenta);
      IntPtr region=mask.GetHrgn(graphics);
      try {
        IntPtr dc=graphics.GetHdc();
        try {
          return SelectClipRgn(dc,region)>1 && PrintWindow(main,dc,flags);
        } finally { graphics.ReleaseHdc(dc); }
      } finally { DeleteObject(region); }
    }
  }
  static string[] CaptureAvatarSlots(IntPtr main,int[] rows,string[] photos,bool directory) {
    if (rows==null || rows.Length==0 || rows.Length%4!=0 || rows.Length>512) return null;
    if (photos!=null && photos.Length!=rows.Length/4) return null;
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
            if (directory) {
              // Only the icon column of a full, standard-height Qt session row.
              int heightPx=rows[i+3]-rows[i+1],size=scale(34);
              if(heightPx<scale(58) || heightPx>scale(76))continue;
              var face=new Rectangle(left+scale(13),top+(heightPx-size)/2,size,size);
              slots[i/2]=face;
              mask.Union(face);
              width=Math.Max(width,face.Right); height=Math.Max(height,face.Bottom);
              continue;
            }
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
          if (!PrintClientMask(main,bitmap,mask,flags)) continue;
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
            sides[i]=directory ? (a>4?"incoming":null) : AvatarSide(a,b);
            if (photos!=null && sides[i]!=null) {
              var slot=slots[i*2+(sides[i]=="outgoing"?1:0)];
              using (var face=bitmap.Clone(slot,PixelFormat.Format24bppRgb))
              using (var small=new Bitmap(face,Math.Min(40,slot.Width),Math.Min(40,slot.Height)))
              using (var bytes=new System.IO.MemoryStream()) {
                small.Save(bytes,ImageFormat.Png);
                photos[i]="data:image/png;base64,"+Convert.ToBase64String(bytes.ToArray());
              }
            }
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
    Rectangle target;
    return ImagePreview(main,left,top,right,bottom,side,out target);
  }
  public static string ImagePreview(IntPtr main,int left,int top,int right,int bottom,string side,out Rectangle target) {
    return ReadImageTile(main,left,top,right,bottom,side,false,out target);
  }
  public static string HistoryImagePreview(IntPtr main,int left,int top,int right,int bottom,string side) {
    Rectangle target;
    return ReadImageTile(main,left,top,right,bottom,side,true,out target);
  }
  static string ReadImageTile(IntPtr main,int left,int top,int right,int bottom,string side,bool history,out Rectangle target) {
    target=Rectangle.Empty;
    try {
      uint affinity;
      if (GetWindowDisplayAffinity(main,out affinity) && affinity!=0) return null;
      int dpi=(int)GetDpiForWindow(main);
      if (dpi<96 || dpi>240 || (side!="incoming" && side!="outgoing")) return null;
      Func<int,int> scale=n=>(n*dpi+48)/96;
      int inset=scale(64), w=Math.Min(right-left-2*inset,scale(320)), h=bottom-top;
      if (w<scale(36) || h<scale(36) || h>scale(400)) return null;
      bool outgoing=side=="outgoing";
      int x=outgoing?right-inset-w:left+inset;
      Point p=new Point { X=x,Y=top }; Rect bounds;
      if (!ScreenToClient(main,ref p) || !GetClientRect(main,out bounds) || p.X<0 || p.Y<0 ||
          p.X+w>bounds.Right || p.Y+h>bounds.Bottom) return null;
      if (!SlotVisible(main,x,top,w,h) || (history && BubbleDirection(main,left,top,right,bottom)=="covered")) {
        if (!history || !IsWindowVisible(main) || IsIconic(main) || (long)bounds.Right*bounds.Bottom>24000000) return null;
        var tile=new Rectangle(p.X,p.Y,w,h);
        using(var mask=new Region(tile))
        foreach(uint flags in new uint[]{3,1})
        using(var bitmap=new Bitmap(tile.Right,tile.Bottom,PixelFormat.Format24bppRgb)) {
          if (!PrintClientMask(main,bitmap,mask,flags)) continue;
          Point stable=new Point { X=x,Y=top };
          if (!ScreenToClient(main,ref stable) || stable.X!=p.X || stable.Y!=p.Y || IsIconic(main)) return null;
          using(var row=bitmap.Clone(tile,PixelFormat.Format24bppRgb)) {
            var crop=PreviewBounds(row,outgoing,dpi);
            if(!crop.IsEmpty)return CropPreview(row,crop);
          }
        }
        return null;
      }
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
        var crop=PreviewBounds(row,outgoing,dpi);
        if (crop.IsEmpty) return null;
        target=new Rectangle(x+crop.X,top+crop.Y,crop.Width,crop.Height);
        return CropPreview(row,crop);
      }
    } catch (Exception) { return null; }
  }
  // The image is the bottom block, aligned to the sender's side. Stop at
  // the background gap above it so a group member's name stays out of the JPEG.
  public static Rectangle PreviewBounds(System.Drawing.Bitmap row,bool outgoing,int dpi) {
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
        (outgoing?w-1-right:left)>min*2) return Rectangle.Empty;
    return new Rectangle(left,top,width,height);
  }
  public static string CropPreview(System.Drawing.Bitmap row,Rectangle crop) {
    int width=crop.Width,height=crop.Height;
    double ratio=Math.Min(1.0,320.0/Math.Max(width,height));
    using (var thumb=new System.Drawing.Bitmap((int)(width*ratio),(int)(height*ratio))) {
      using (var graphics=System.Drawing.Graphics.FromImage(thumb)) {
        graphics.DrawImage(row,new System.Drawing.Rectangle(0,0,thumb.Width,thumb.Height),
            crop.Left,crop.Top,width,height,System.Drawing.GraphicsUnit.Pixel);
      }
      using (var stream=new System.IO.MemoryStream()) {
        thumb.Save(stream,System.Drawing.Imaging.ImageFormat.Jpeg);
        return "data:image/jpeg;base64,"+Convert.ToBase64String(stream.ToArray());
      }
    }
  }
  // The user may already have an image open. Sample only its Weixin-owned
  // client surface, without activating, moving, opening or closing a window.
  // Never copy the desktop, toolbar, clipboard, or an unmatched viewer image.
  static bool PhotoViewerTitle(IntPtr view) {
    string title=WindowText(view);
    return title=="图片和视频" || title=="Photos and Videos" || title=="圖片和影片";
  }
  static bool IsPhotoViewer(IntPtr view,int pid) {
    int actual; uint affinity;
    if(view==IntPtr.Zero || GetWindowThreadProcessId(view,out actual)==0 || actual!=pid ||
       !IsWindowVisible(view) || IsIconic(view) || GetAncestor(view,2)!=view ||
       !GetWindowDisplayAffinity(view,out affinity) || affinity!=0)return false;
    return PhotoViewerTitle(view);
  }
  // Zero only means absent. A minimized, protected or ambiguous viewer is
  // occupied too. Never reuse or close it on behalf of an image fetch.
  public static IntPtr PhotoViewer(IntPtr main,int pid) {
    IntPtr view=IntPtr.Zero, occupied=new IntPtr(-1);
    if(main==IntPtr.Zero || WindowProcess(main)!=pid)return occupied;
    foreach(IntPtr h in ProcessWindows(pid)) {
      if(h==main || !IsWindowVisible(h) || !PhotoViewerTitle(h))continue;
      if(view!=IntPtr.Zero || !IsPhotoViewer(h,pid))return occupied;
      view=h;
    }
    return view;
  }
  public static int ClickPhoto(IntPtr main,int pid,int x,int y,uint tick) {
    if(PhotoViewer(main,pid)!=IntPtr.Zero || GetForegroundWindow()!=main || InputTick()!=tick)return -1;
    return ClickVerifiedClient(main,pid,x,y,false,tick);
  }
  public static bool CloseFetchedViewer(IntPtr main,int pid,IntPtr view,uint tick) {
    if(view==main || !IsPhotoViewer(view,pid) || PhotoViewer(main,pid)!=view ||
        GetForegroundWindow()!=view || WxTyping.Blocked() || InputTick()!=tick)return false;
    UIntPtr result;
    return SendMessageTimeout(view,0x0010,IntPtr.Zero,IntPtr.Zero,0x23,800,out result)!=IntPtr.Zero;
  }
  static Bitmap SmallSample(Bitmap source,Rectangle bounds) {
    var small=new Bitmap(48,36,PixelFormat.Format24bppRgb);
    using(var g=Graphics.FromImage(small)) {
      g.InterpolationMode=System.Drawing.Drawing2D.InterpolationMode.HighQualityBicubic;
      g.PixelOffsetMode=System.Drawing.Drawing2D.PixelOffsetMode.Half;
      g.DrawImage(source,new Rectangle(0,0,48,36),bounds,GraphicsUnit.Pixel);
    }
    return small;
  }
  static bool SamePicture(Bitmap a,Bitmap b) {
    double x=0,y=0,xx=0,yy=0,xy=0,err=0,n=0;
    // Ignore WeChat's rounded thumbnail corners. A flat field or a similar
    // aspect ratio alone cannot establish an image match.
    for(int j=1;j<35;j++) for(int i=1;i<47;i++) {
      Color p=a.GetPixel(i,j),q=b.GetPixel(i,j);
      double u=(p.R+2*p.G+p.B)/4.0,v=(q.R+2*q.G+q.B)/4.0;
      x+=u;y+=v;xx+=u*u;yy+=v*v;xy+=u*v;n++;
      err+=Math.Abs(p.R-q.R)+Math.Abs(p.G-q.G)+Math.Abs(p.B-q.B);
    }
    double vx=xx-x*x/n,vy=yy-y*y/n;
    return vx>n*20 && vy>n*20 && err/(n*3)<10 && xy-x*y/n>0.94*Math.Sqrt(vx*vy);
  }
  // WeChat caps very wide/tall thumbnails at 3:1, but the viewer shows
  // the whole picture. Only infer its edges from symmetric, solid padding.
  static int ViewerMargin(Bitmap canvas,bool vertical,bool reverse,int background) {
    int depth=vertical?canvas.Height:canvas.Width;
    int span=vertical?canvas.Width:canvas.Height;
    for(int i=2;i<depth/2;i++) {
      int d=reverse?depth-1-i:i;
      for(int j=1;j<32;j++) {
        int t=span*j/32;
        var pixel=vertical?canvas.GetPixel(t,d):canvas.GetPixel(d,t);
        if(pixel.ToArgb()!=background)return i==2?0:i;
      }
    }
    return depth/2;
  }
  static Rectangle PaddedViewerPhoto(Bitmap canvas) {
    if(canvas.Width<48 || canvas.Height<48)return Rectangle.Empty;
    Color bg=canvas.GetPixel(3,3);
    if(Math.Abs(bg.R-bg.G)>3 || Math.Abs(bg.B-bg.G)>3)return Rectangle.Empty;
    int color=bg.ToArgb();
    int top=ViewerMargin(canvas,true,false,color),bottom=ViewerMargin(canvas,true,true,color);
    int left=ViewerMargin(canvas,false,false,color),right=ViewerMargin(canvas,false,true,color);
    if(Math.Abs(left-right)>2 || Math.Abs(top-bottom)>2 || Math.Max(top,left)<4 ||
       canvas.Width-left-right<48 || canvas.Height-top-bottom<48)return Rectangle.Empty;
    return Rectangle.FromLTRB(left,top,canvas.Width-right,canvas.Height-bottom);
  }
  static bool MatchesPaddedPhoto(Bitmap canvas,Rectangle area,Bitmap small,int width,int height) {
    double scale=Math.Min((double)area.Width/width,(double)area.Height/height);
    if(scale<1.45)return false;
    int w=(int)Math.Round(width*scale),h=(int)Math.Round(height*scale);
    // For a normal thumbnail require the original aspect ratio. For a
    // capped one verify the centre slice and retain the original edges.
    if(area.Width-w>2 || area.Height-h>2) {
      if(Math.Abs(Math.Max(width,height)-3*Math.Min(width,height))>3 ||
         (width>height ? area.Height-h>2 : area.Width-w>2) ||
         w<area.Width*0.7 || h<area.Height*0.7)return false;
    }
    var centre=new Rectangle(area.Left+(area.Width-w)/2,area.Top+(area.Height-h)/2,w,h);
    using(var sample=SmallSample(canvas,centre))return SamePicture(small,sample);
  }
  public static string[] MatchViewerCopy(Bitmap canvas,string[] previews) {
    if(canvas==null || previews==null || previews.Length>100)return null;
    int match=-1;
    Rectangle? padded=null;
    Rectangle crop=Rectangle.Empty;
    for(int i=0;i<previews.Length;i++) {
      string url=previews[i], prefix="data:image/jpeg;base64,";
      if(url==null || !url.StartsWith(prefix,StringComparison.Ordinal) || url.Length>220000)continue;
      using(var bytes=new System.IO.MemoryStream(Convert.FromBase64String(url.Substring(prefix.Length))))
      using(var photo=new Bitmap(bytes)) {
        if(photo.Width<32 || photo.Height<32 || photo.Width>320 || photo.Height>320)continue;
        double scale=Math.Min((double)canvas.Width/photo.Width,(double)canvas.Height/photo.Height);
        if(scale<1.45)continue;
        int w=(int)Math.Round(photo.Width*scale),h=(int)Math.Round(photo.Height*scale);
        var area=new Rectangle((canvas.Width-w)/2,(canvas.Height-h)/2,w,h);
        using(var a=SmallSample(photo,new Rectangle(0,0,photo.Width,photo.Height))) {
          bool same;
          using(var b=SmallSample(canvas,area))same=SamePicture(a,b);
          if(!same) {
            if(!padded.HasValue)padded=PaddedViewerPhoto(canvas);
            area=padded.Value;
            if(area.IsEmpty || !MatchesPaddedPhoto(canvas,area,a,photo.Width,photo.Height))continue;
          }
        }
        if(match>=0)return null;
        match=i;crop=area;
      }
    }
    if(match<0)return null;
    using(var copy=canvas.Clone(crop,PixelFormat.Format24bppRgb))
    using(var output=new System.IO.MemoryStream()) {
      copy.Save(output,System.Drawing.Imaging.ImageFormat.Png);
      if(output.Length>1100000) {
        output.SetLength(0);output.Position=0;
        copy.Save(output,System.Drawing.Imaging.ImageFormat.Jpeg);
      }
      if(output.Length>1100000)return null;
      string type=output.GetBuffer()[0]==137?"png":"jpeg";
      return new string[]{match.ToString(),"data:image/"+type+";base64,"+Convert.ToBase64String(output.ToArray())};
    }
  }
  public static string[] OpenViewerCopy(IntPtr main,int pid,string[] previews) {
    return OpenViewerCopy(main,pid,previews,IntPtr.Zero);
  }
  public static string[] OpenViewerCopy(IntPtr main,int pid,string[] previews,IntPtr expected) {
    try {
      int actual;
      if(main==IntPtr.Zero || GetWindowThreadProcessId(main,out actual)==0 || actual!=pid)return null;
      IntPtr view=IntPtr.Zero;
      foreach(IntPtr h in ProcessWindows(pid)) {
        if(h==main || !IsPhotoViewer(h,pid))continue;
        if(view!=IntPtr.Zero)return null;
        view=h;
      }
      Rect r;
      if(view==IntPtr.Zero || (expected!=IntPtr.Zero && view!=expected) || !GetClientRect(view,out r))return null;
      int dpi=(int)GetDpiForWindow(view);
      if(dpi<96 || dpi>240 || r.Right<160 || r.Bottom<180 || (long)r.Right*r.Bottom>10000000)return null;
      int top=(41*dpi+48)/96;
      var area=new Rectangle(1,top,r.Right-2,r.Bottom-top-1);
      using(var surface=new Bitmap(r.Right,r.Bottom,PixelFormat.Format24bppRgb))
      using(var mask=new Region(area)) {
        foreach(uint flags in new uint[]{3,1}) {
          if(expected!=IntPtr.Zero && GetForegroundWindow()!=expected)return null;
          if(!IsPhotoViewer(view,pid) || !PrintClientMask(view,surface,mask,flags))continue;
          Rect fresh;
          if((expected!=IntPtr.Zero && GetForegroundWindow()!=expected) ||
             !IsPhotoViewer(view,pid) || !GetClientRect(view,out fresh) ||
             fresh.Right!=r.Right || fresh.Bottom!=r.Bottom)return null;
          using(var canvas=surface.Clone(area,PixelFormat.Format24bppRgb)) {
            var result=MatchViewerCopy(canvas,previews);
            if(result!=null)return result;
          }
        }
      }
    } catch(Exception) { /* A closed or inaccessible viewer must not break history. */ }
    return null;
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
      if(menu==main && !right && sent==0)InboxInputRejected=true;
      if (sent == 1) SendInput(1,new[] { events[1] },size);
      return sent == 2 ? 1 : sent == 0 ? -1 : 0;
    } finally {
      if (GetPhysicalCursorPos(out current) && current.X == physicalX && current.Y == physicalY)
        SetPhysicalCursorPos(previous.X, previous.Y);
    }
  }
  static int ClickVerifiedClient(IntPtr main,int pid,int physicalX,int physicalY,bool searchPopup,uint? expectedInput=null) {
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
      if(expectedInput.HasValue && (PhotoViewer(main,pid)!=IntPtr.Zero ||
          GetForegroundWindow()!=main || InputTick()!=expectedInput.Value))return -1;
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
`;
