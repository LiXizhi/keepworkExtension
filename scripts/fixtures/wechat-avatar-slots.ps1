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
    public Bitmap Photo;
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
        if(Photo!=null) {
            e.Graphics.FillRectangle(Brushes.Black,0,0,ClientSize.Width,Px(41));
            e.Graphics.DrawImageUnscaled(Photo,1,Px(41));
            return;
        }
        using(var texture=new Bitmap(100,100)) {
            for(int i=0;i<100;i++) for(int j=0;j<100;j++)
                texture.SetPixel(i,j,Color.FromArgb(80+i,50+j,12));
            for(int i=0;i<4;i++) {
                var y=Px(10+85*i)+Px(6);
                if(i==0 || i==2) e.Graphics.DrawImage(texture,Px(10)+Px(20),y,Px(32),Px(32));
                if(i==1 || i==2) e.Graphics.DrawImage(texture,Px(510)-Px(52),y,Px(32),Px(32));
            }
            e.Graphics.DrawImage(texture,Px(85),Px(375),Px(180),Px(105));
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
    $photos=[string[]]::new(4)
    $sides=[WxWindow]::HistoryBubbleSlots($test.Handle,$rects,$photos)
    if (($sides -join ',') -cne $result -or $photos[2] -or $photos[3]) { throw 'ambiguous avatar' }
    foreach ($photo in $photos[0..1]) {
        if (!$photo.StartsWith('data:image/png;base64,iVBORw0KGgo') -or $photo.Length -gt 10000) { throw 'avatar missing' }
    }
    $icons=[WxWindow]::SessionAvatarSlots($test.Handle,$rects)
    if (!$icons[0] -or $icons[1] -or !$icons[2] -or $icons[3]) { throw 'wrong directory avatar column' }
    $preview=[WxWindow]::HistoryImagePreview($test.Handle,($p.X+$test.Px(10)),($p.Y+$test.Px(360)),($p.X+$test.Px(510)),($p.Y+$test.Px(490)),'incoming')
    if (!$preview -or !$preview.StartsWith('data:image/jpeg;base64,/9j/')) { throw 'covered image absent' }
    # Generate a nonuniform picture and its own independently encoded thumbnail.
    $canvas=[Drawing.Bitmap]::new(800,460)
    try {
        $g=[Drawing.Graphics]::FromImage($canvas)
        $g.Clear([Drawing.Color]::White)
        $g.FillEllipse([Drawing.Brushes]::RoyalBlue,100,30,230,280)
        $g.FillRectangle([Drawing.Brushes]::DarkRed,455,60,240,375)
        $g.Dispose()
        $small=[WxWindow]::CropPreview($canvas,[Drawing.Rectangle]::new(0,0,800,460))
        $copy=[WxWindow]::MatchViewerCopy($canvas,[string[]]@($preview,$small))
        if (!$copy -or $copy[0] -ne '1' -or !$copy[1].StartsWith('data:image/png;base64,')) { throw 'missing large copy' }
        if ([WxWindow]::MatchViewerCopy($canvas,[string[]]@($small,$small))) { throw 'ambiguous viewer' }
        if ([WxWindow]::MatchViewerCopy($canvas,[string[]]@($preview))) { throw 'unrelated viewer' }
        $viewer=[SyntheticHistoryClient]::new()
        try {
            $viewer.Text='图片和视频'
            $viewer.Photo=$canvas
            $viewer.ClientSize=[Drawing.Size]::new(802,(461+$viewer.Px(41)))
            $viewer.Show()
            $viewer.Refresh()
            [Windows.Forms.Application]::DoEvents()
            $focus=[WxWindow]::GetForegroundWindow()
            $rendered=[WxWindow]::OpenViewerCopy($test.Handle,$PID,[string[]]@($small))
            if (!$rendered -or $rendered[0] -ne '0' -or !$rendered[1].StartsWith('data:image/png;base64,')) { throw 'missing rendered copy' }
            if ($focus -ne [WxWindow]::GetForegroundWindow()) { throw 'unexpected focus change' }
            $viewer.Text='unrelated'
            if ([WxWindow]::OpenViewerCopy($test.Handle,$PID,[string[]]@($small))) { throw 'unrelated window captured' }
        } finally { $viewer.Dispose() }
        $canvas.RotateFlip([Drawing.RotateFlipType]::Rotate180FlipNone)
        if ([WxWindow]::MatchViewerCopy($canvas,[string[]]@($small))) { throw 'same size but different picture' }
    } finally { $canvas.Dispose() }
    # A 3:1 chat thumbnail is a centred slice of this wider photo.
    # The viewer shows both edges, with even padding outside the photo.
    $wide=[Drawing.Bitmap]::new(856,258)
    try {
        $g=[Drawing.Graphics]::FromImage($wide)
        $g.Clear([Drawing.Color]::FromArgb(12,12,18))
        $g.FillRectangle([Drawing.Brushes]::DarkGreen,0,0,28,258)
        $g.FillRectangle([Drawing.Brushes]::DarkRed,828,0,28,258)
        $g.FillRectangle([Drawing.Brushes]::SlateGray,466,24,317,36)
        foreach ($j in 0..4) { $g.FillRectangle([Drawing.Brushes]::White,86,(116+24*$j),(520-57*$j),9) }
        $g.Dispose()
        $thumb=[Drawing.Bitmap]::new(246,82)
        try {
            $g=[Drawing.Graphics]::FromImage($thumb)
            $g.InterpolationMode=[Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
            $g.DrawImage($wide,[Drawing.Rectangle]::new(0,0,246,82),41,0,774,258,[Drawing.GraphicsUnit]::Pixel)
            $g.Dispose()
            $slice=[WxWindow]::CropPreview($thumb,[Drawing.Rectangle]::new(0,0,246,82))
        } finally { $thumb.Dispose() }
        foreach ($size in @(@(856,459),@(1024,600))) {
            $frame=[Drawing.Bitmap]::new($size[0],$size[1])
            try {
                $g=[Drawing.Graphics]::FromImage($frame)
                $g.Clear([Drawing.Color]::FromArgb(247,247,247))
                $g.DrawImageUnscaled($wide,[int](($size[0]-856)/2),[int](($size[1]-258)/2))
                $g.Dispose()
                $result=[WxWindow]::MatchViewerCopy($frame,[string[]]@($small,$slice))
                if (!$result -or $result[0] -ne '1') { throw 'missing wide viewer copy' }
                $bytes=[IO.MemoryStream]::new([Convert]::FromBase64String($result[1].Split(',')[1]))
                $copy=[Drawing.Bitmap]::new($bytes)
                try {
                    if ($copy.Width -ne 856 -or $copy.Height -ne 258 -or
                        $copy.GetPixel(0,0).ToArgb() -ne [Drawing.Color]::DarkGreen.ToArgb() -or
                        $copy.GetPixel(855,257).ToArgb() -ne [Drawing.Color]::DarkRed.ToArgb()) {throw 'wrong wide crop'}
                } finally { $copy.Dispose();$bytes.Dispose() }
                if ([WxWindow]::MatchViewerCopy($frame,[string[]]@($slice,$slice))) { throw 'duplicate wide photo' }
                $frame.RotateFlip([Drawing.RotateFlipType]::Rotate90FlipNone)
                $wide.RotateFlip([Drawing.RotateFlipType]::Rotate90FlipNone)
                $vertical=[WxWindow]::CropPreview($wide,[Drawing.Rectangle]::new(0,41,258,774))
                if (![WxWindow]::MatchViewerCopy($frame,[string[]]@($vertical))) { throw 'missing tall viewer copy' }
                $wide.RotateFlip([Drawing.RotateFlipType]::Rotate270FlipNone)
                $frame.RotateFlip([Drawing.RotateFlipType]::Rotate270FlipNone)
                $frame.RotateFlip([Drawing.RotateFlipType]::Rotate180FlipNone)
                if ([WxWindow]::MatchViewerCopy($frame,[string[]]@($slice))) { throw 'wrong wide photo' }
                $g=[Drawing.Graphics]::FromImage($frame)
                $g.Clear([Drawing.Color]::White)
                $g.Dispose()
                if ([WxWindow]::MatchViewerCopy($frame,[string[]]@($slice))) { throw 'empty viewer' }
                # The actual photo is only 1.22 times as tall as the preview.
                # Padding must not count toward the required scale.
                $g=[Drawing.Graphics]::FromImage($frame)
                $g.DrawImage($wide,[Drawing.Rectangle]::new([int](($size[0]-332)/2),[int](($size[1]-100)/2),332,100))
                $g.Dispose()
                if ([WxWindow]::MatchViewerCopy($frame,[string[]]@($slice))) { throw 'undersized wide photo' }
            } finally { $frame.Dispose() }
        }
    } finally { $wide.Dispose() }
    $test.Hide()
    if ([WxWindow]::HistoryBubbleDirections($test.Handle,$rects)) {throw 'read hidden target'}
    'synthetic client pass'
} finally { $test.Dispose() }
