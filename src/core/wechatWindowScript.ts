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
Add-Type -ReferencedAssemblies System.dll,System.Core.dll,Accessibility.dll,System.Drawing.dll -TypeDefinition @'
using System;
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
      if (a>=20 && b>=1 && b<=4) return "incoming";
      if (b>=20 && a>=1 && a<=4) return "outgoing";
    } catch (Exception) { /* Missing DPI support or an unavailable display. */ }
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
function Select-Grant($persona, $offerSessionSend, $offerChatRead) {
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
                $label.Text = '分身「' + $persona + '」申请在连接或手动检查时读取所选微信主窗口中可见的会话名称、摘要和时间。点击同步全部会话或定位会话时会滚动列表。最小化的窗口会还原。断开连接、微信窗口关闭或助手重启后授权失效。请选择要授权的窗口。'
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
            if ($imageOption -and $imageOption.Checked) { $grant.imagePreview=$true }
        }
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
    if (!$list -or $list.Current.ProcessId -ne $grant.pid) {
        return @{status='未能读取会话列表，请在微信主窗口打开聊天页；当前版本可能未提供无障碍会话信息'}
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
function Read-ChatWindow($packet) {
    $grant=$packet.window; $recipient=$packet.recipient
    # ConvertFrom-Json can materialize a JSON integer as Int32 or Int64.
    if (!([object]::Equals($grant.chatReadVersion,1) -or [object]::Equals($grant.chatReadVersion,[long]1))) { throw 'chat-permission' }
    if ($recipient -isnot [string] -or [string]::IsNullOrWhiteSpace($recipient) -or $recipient.Length -gt 200 -or
        $recipient -match '[\p{Cc}\p{Zl}\p{Zp}\u202A-\u202E\u2066-\u2069]') { throw 'chat-name' }
    $handle=Resolve-Grant $grant
    if (!$handle) { throw 'gone' }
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
                if ($side -ceq 'covered' -and !$triedFocus -and [WxWindow]::GetForegroundWindow() -ne $handle) {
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
    if ($request.action -eq 'select') { $value=Select-Grant $request.persona $request.offerSessionSend $request.offerChatRead }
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
    @{ok=$false;error=$message} | ConvertTo-Json -Compress
} finally {
    if ($null -ne $request.typingEvent -and [WxTyping]::Signal) { [WxTyping]::Signal.Dispose() }
}
`;
