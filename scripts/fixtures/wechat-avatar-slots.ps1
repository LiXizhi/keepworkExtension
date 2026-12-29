# Draw in the test process only, off screen and without activation.
$ErrorActionPreference='Stop'
# NATIVE_AVATAR_FUNCTIONS
[void][WxWindow]::SetProcessDPIAware()
Add-Type -ReferencedAssemblies System.Drawing.dll,System.Windows.Forms.dll -TypeDefinition @'
using System;
using System.Drawing;
using System.Windows.Forms;
using System.Runtime.InteropServices;
public class SyntheticHistoryClient : Form {
    [DllImport("user32.dll")] public static extern int GetDpiForWindow(IntPtr hwnd);
    protected override bool ShowWithoutActivation { get { return true; } }
    public SyntheticHistoryClient() {
        StartPosition=FormStartPosition.Manual;
        FormBorderStyle=FormBorderStyle.None;
        ShowInTaskbar=false;
        Location=new Point(-11000,-11000);
        ClientSize=new Size(1400,1100);
        BackColor=Color.White;
    }
    public int Px(int n) {return (n*GetDpiForWindow(Handle)+48)/96;}
    protected override void OnPaint(PaintEventArgs e) {
        using(var texture=new Bitmap(100,100)) {
            for(int i=0;i<100;i++) for(int j=0;j<100;j++)
                texture.SetPixel(i,j,Color.FromArgb(80+i,50+j,12));
            for(int i=0;i<4;i++) {
                var y=Px(10+85*i)+Px(6);
                if(i==0 || i==2) e.Graphics.DrawImage(texture,Px(10)+Px(20),y,Px(32),Px(32));
                if(i==1 || i==2) e.Graphics.DrawImage(texture,Px(510)-Px(52),y,Px(32),Px(32));
            }
        }
    }
}
'@
$test=[SyntheticHistoryClient]::new()
try {
    $test.Show()
    $test.Refresh()
    [Windows.Forms.Application]::DoEvents()
    $p=$test.PointToScreen([Drawing.Point]::Empty)
    $rects=[int[]]@(foreach ($i in 0..3) {
        ($p.X+$test.Px(10)); ($p.Y+$test.Px(10+85*$i)); ($p.X+$test.Px(510)); ($p.Y+$test.Px(75+85*$i))
    })
    $r=[WxWindow]::HistoryBubbleDirections($test.Handle,$rects)
    $result=($r -join ',')
    if ($result -cne 'incoming,outgoing,,') { throw ('Wrong directions '+$result) }
    $test.Hide()
    if ([WxWindow]::HistoryBubbleDirections($test.Handle,$rects)) {throw 'read hidden target'}
    'synthetic client pass'
} finally { $test.Dispose() }
