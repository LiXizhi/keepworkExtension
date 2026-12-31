# Dot-sourced only by the MCP helper, with its verified model path as the sole argument.
param([Parameter(Mandatory=$true)][string]$ModelPath)
$script:WxModelPath=$ModelPath
$script:WxSession=$null

function Start-WechatRecognizer {
    if ($null -ne $script:WxSession) { return }
    # Protect the verified bytes against replacement until WinML has loaded them.
    $file=[IO.File]::Open($script:WxModelPath,'Open','Read','Read')
    $sha=[Security.Cryptography.SHA256]::Create()
    try {
        $digest=[BitConverter]::ToString($sha.ComputeHash($file)).Replace('-','')
        if ($digest -cne '81F1D266B266B64F31462A62A975F611FA1D1C9332C24344F8E50CFE39CEF188') { throw 'ocr-model' }
        $null=[Windows.AI.MachineLearning.LearningModel,Windows.AI.MachineLearning,ContentType=WindowsRuntime]
        $model=[Windows.AI.MachineLearning.LearningModel]::LoadFromFilePath($script:WxModelPath)
        $script:WxLabels=[string[]](($model.Metadata | Where-Object Key -eq 'character').Value.Split([char]10))
        if ($script:WxLabels.Length -ne 6623) { throw 'ocr-model' }
        $script:WxSession=[Windows.AI.MachineLearning.LearningModelSession]::new($model)
    } finally { $sha.Dispose(); $file.Dispose() }
}

function Initialize-WechatTextLayout {
    if ('Keepwork.Wechat.TextLayout' -as [type]) { return }
    Add-Type -ReferencedAssemblies System.dll,System.Core.dll,System.Drawing.dll -TypeDefinition @'
using System;
using System.Drawing;
using System.Drawing.Imaging;
using System.Collections.Generic;
using System.Runtime.InteropServices;

namespace Keepwork.Wechat {
    public sealed class Word {
        public string Text;
        public RectangleF BoundingRect;
        public float Confidence;
    }

    // Inputs are cropped text (never whole screenshots). Keep coordinates in
    // that bitmap's pixels, including any caller-provided scaling or padding.
    public sealed class TextLayout {
        public Rectangle Bounds;
        public int Width;
        public float[] Input;
        List<float> Spaces;

        public static IEnumerable<TextLayout> Lines(Bitmap image) {
            int w=image.Width, h=image.Height;
            if (w<3 || h<4 || w>8192 || h>16384 || (long)w*h>20000000) yield break;
            var pixels=new byte[w*h];
            var ink=new byte[w*h];
            var rows=new int[h];
            var hist=new int[256];
            var bytes=new byte[w*4];
            using (var bitmap=image.Clone(new Rectangle(0,0,w,h), PixelFormat.Format32bppRgb)) {
                var data=bitmap.LockBits(new Rectangle(0,0,w,h),ImageLockMode.ReadOnly,PixelFormat.Format32bppRgb);
                try {
                    for(int y=0;y<h;y++) {
                        Marshal.Copy(IntPtr.Add(data.Scan0,y*data.Stride),bytes,0,bytes.Length);
                        Array.Clear(hist,0,hist.Length);
                        int bg=0,green=0;
                        for(int x=0;x<w;x++) {
                            byte p=(byte)((bytes[4*x]+2*bytes[4*x+1]+bytes[4*x+2])/4);
                            int g=bytes[4*x+1];
                            if(g-bytes[4*x+2]>65 && g-bytes[4*x]>35) green++;
                            pixels[y*w+x]=p;
                            if(++hist[p]>hist[bg]) bg=p;
                        }
                        // Normalize a light/dark or highlighted row to dark text
                        // on white. Adjacent rows in a composite can have different backgrounds.
                        bool inverse=bg<110 || (bg<190 && green>w/3);
                        for(int x=0;x<w;x++) {
                            int p=pixels[y*w+x];
                            int delta=inverse ? p-bg : bg-p;
                            byte v=(byte)Math.Min(255,Math.Max(0,delta*255/(inverse ? 255-bg : bg)));
                            ink[y*w+x]=v;
                            if(v>=38) rows[y]++;
                        }
                        if(rows[y]>w*0.92) rows[y]=0;
                    }
                } finally {bitmap.UnlockBits(data);}
            }
            for(int y=0;y<h;y++){
                if(rows[y]==0) continue;
                int top=y,bottom=y;
                while(y+1<h && y-bottom<=1) {
                    if(rows[++y]>0) bottom=y;
                }
                // Descenders such as an underscore in a WeChat ID may be
                // isolated by several white rows. Include a nearby short stroke,
                // but do not fold the next text line or a separator into this one.
                int next=y+1, tolerance=(bottom-top+1)/3;
                while(next<h && next-bottom<=tolerance && rows[next]==0) next++;
                if(next<h && next-bottom<=tolerance && rows[next]>0) {
                    int end=next;
                    while(end+1<h && rows[end+1]>0) end++;
                    if(end-next+1<=Math.Max(2,tolerance/2) &&
                        rows[next]<(bottom-top+1)*2) {
                        bottom=end;
                        y=end;
                    }
                }
                int height=bottom-top+1;
                if(height<3) continue;
                int left=-1,right=-1;
                // Split only at clear column breaks, e.g. the time to the right of a title.
                int gap=Math.Max(8,(int)(height*0.86));
                for(int x=0;x<=w;x++) {
                    bool occupied=false;
                    if(x<w) for(int j=top;j<=bottom;j++) {
                        if(ink[j*w+x]>=38) { occupied=true; break; }
                    }
                    if(occupied) {
                        if(left<0) left=x;
                        right=x;
                    }
                    if(left>=0 && (x==w || x-right>=gap)) {
                        int width=right-left+1;
                        if(width>=2) yield return Sample(ink,w,new Rectangle(left,top,width,height));
                        left=right=-1;
                    }
                }
            }
        }

        static TextLayout Sample(byte[] ink,int stride,Rectangle r) {
            // PP-OCRv4 uses a three-channel NCHW input, height 48 and [-1,1] normalization.
            float zoom=Math.Min(34f/r.Height,2040f/r.Width);
            int cropped=Math.Max(2,(int)Math.Round(r.Width*zoom));
            int width=Math.Max(32,(cropped+15)/8*8);
            var input=new float[3*48*width];
            int dx=(width-cropped)/2;
            float dy=(48-r.Height*zoom)/2;
            for(int y=0;y<48;y++) {
                float py=(y-dy+0.5f)/zoom-0.5f;
                for(int x=0;x<width;x++) {
                    float px=(x-dx+0.5f)/zoom-0.5f;
                    float value=1;
                    if(px>=-0.5f && py>=-0.5f && px<r.Width-0.5f && py<r.Height-0.5f) {
                        px=Math.Max(0,px);py=Math.Max(0,py);
                        int a=(r.Top+(int)py)*stride+r.Left+(int)px;
                        int b=(int)px+1<r.Width ? a+1 : a;
                        int n=(int)py+1<r.Height ? stride : 0;
                        float f=px-(int)px,g=py-(int)py;
                        value-=((1-g)*((1-f)*ink[a]+f*ink[b])+g*((1-f)*ink[a+n]+f*ink[b+n]))/127.5f;
                    }
                    input[y*width+x]=value;
                }
            }
            int plane=width*48;
            Array.Copy(input,0,input,plane,plane);
            Array.Copy(input,0,input,2*plane,plane);
            // CTC sometimes omits a visible space between two Chinese glyphs.
            // Keep candidate whitespace locations for a check after decoding.
            var spaces=new List<float>();
            int blank=0;
            for(int x=0;x<r.Width;x++) {
                int y=r.Top;
                while(y<r.Bottom && ink[y*stride+r.Left+x]<38) y++;
                if(y==r.Bottom) { blank++; continue; }
                if(blank>=r.Height*0.26f) spaces.Add((x-blank*0.5f)/r.Width);
                blank=0;
            }
            return new TextLayout {Bounds=r,Width=width,Input=input,Spaces=spaces};
        }

        static bool Cjk(string value) {
            return value.Length==1 && value[0]>=0x4e00 && value[0]<=0x9fff;
        }

        // CTC tokens have no native bounding boxes. Use their order and
        // character widths for approximate X positions within each detected run.
        public List<Word> Decode(object data,string[] labels) {
            var output=(IReadOnlyList<float>)data;
            int count=labels.Length+2;
            if(output.Count%count!=0) throw new InvalidOperationException("ocr-model");
            var words=new List<Word>();
            int previous=0;
            float span=0;
            for(int step=0;step<output.Count;step+=count) {
                int best=0;
                float probability=output[step];
                for(int j=1;j<count;j++) {
                    float v=output[step+j];
                    if(v>probability) {best=j;probability=v;}
                }
                if(best!=0 && best!=previous) {
                    string label=best==count-1?" ":labels[best-1];
                    float units=label.Length>0 && label[0]<128?0.55f:1;
                    words.Add(new Word{Text=label,Confidence=probability,
                        BoundingRect=new RectangleF(span,Bounds.Y,units,Bounds.Height)});
                    span+=units;
                }
                previous=best;
            }
            // Chinese text only. Never alter account numbers, punctuation
            // or Latin spellings based on an estimated gap.
            for(int i=1;i<words.Count;i++) {
                if(!Cjk(words[i-1].Text) || !Cjk(words[i].Text)) continue;
                float boundary=words[i].BoundingRect.X;
                if(Spaces.Exists(x=>Math.Abs(x*span-boundary)<0.30f)) {
                    var b=words[i].BoundingRect;
                    float confidence=Math.Min(words[i-1].Confidence,words[i].Confidence);
                    words.Insert(i++,new Word {Text=" ", Confidence=confidence,
                        BoundingRect=new RectangleF(b.X,b.Y,0,b.Height)});
                }
            }
            foreach(var word in words) {
                var b=word.BoundingRect;
                word.BoundingRect=new RectangleF(Bounds.X+Bounds.Width*b.X/span,b.Y,Bounds.Width*b.Width/span,b.Height);
            }
            return words;
        }
    }
}
'@
}

function Read-BundledVisualWords($image,$chat=$false) {
    if (!$image) { return }
    try {
        Initialize-WechatTextLayout
        Start-WechatRecognizer
        $lastY=-1
        $text=''
        foreach ($line in [Keepwork.Wechat.TextLayout]::Lines($image)) {
            $binding=[Windows.AI.MachineLearning.LearningModelBinding]::new($script:WxSession)
            $tensor=[Windows.AI.MachineLearning.TensorFloat]::CreateFromArray([long[]](1,3,48,$line.Width),$line.Input)
            try {
                $binding.Bind('x',$tensor)
                $result=$script:WxSession.Evaluate($binding,'')
                if (!$result.Succeeded) { throw 'ocr-model' }
                $output=$result.Outputs.Value
                try { $words=$line.Decode($output.GetAsVectorView(),$script:WxLabels) }
                finally { $output.Dispose() }
                if ($chat) {
                    $run=($words.Text -join '').Trim()
                    if (!$run) { continue }
                    if ($lastY -ne $line.Bounds.Y) {
                        if ($text) { $text }
                        $text=$run
                        $lastY=$line.Bounds.Y
                    } else { $text+=' '+$run }
                } else { $words }
            } finally { $binding.Clear(); $tensor.Dispose() }
        }
        if ($chat -and $text) { $text }
    } catch { throw 'ocr-model' }
}
