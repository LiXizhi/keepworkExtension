const test = require('node:test');
const {randomUUID} = require('node:crypto');
const fs = require('node:fs');
const path = require('node:path');
const os = require('node:os');
const http = require('node:http');
const exec = require('node:util').promisify(require('node:child_process').execFile);

test('Mac WeChat reads and fills a local fixture and isolates persistent profiles across processes',{
  skip:process.platform!=='darwin'||parseInt(os.release())<23, timeout:60000
},async()=>{
  const dir=fs.mkdtempSync(path.join(os.tmpdir(),'kw-webchat-'));
  const bin=path.join(dir,'fixture'), cwd=path.resolve(__dirname,'..');
  const server=http.createServer((req,res)=>{
    res.writeHead(200,{'Content-Type':'text/html;charset=utf-8'});
    res.end(`<div class="chat_list"><div class="chat_item active">Fixture</div></div>
      <div class="box_hd"><span class="title_name">Fixture</span></div>
      <div class="chat_bd scroll-content"><div class="message" data-msgid="1"><div class="bubble left"><p class="plain">你好</p></div></div></div>
      <div class="box_ft"><div id="editArea" style="height:50px" contenteditable="true"></div><a class="btn_send">发送</a></div>
      <script>
        const template=document.querySelector('.message').cloneNode(true);
        document.querySelector('.btn_send').onclick=()=>{
          const editor=document.querySelector('#editArea'),msg=template.cloneNode(true);
          msg.dataset.msgid=String(document.querySelectorAll('.message').length+1);
          msg.querySelector('.bubble').className='bubble right';
          msg.querySelector('.plain').textContent=editor.innerText;
          document.querySelector('.chat_bd').append(msg);
          editor.replaceChildren();
        };
      </script>`);
  });
  try{
    await exec('clang',['-fobjc-arc','-framework','Cocoa','-framework','WebKit','-framework','QuartzCore','tests/fixtures/wechat_web_macos.m','-o',bin],{cwd});
    await new Promise(resolve=>server.listen(0,'127.0.0.1',resolve));
    const run=(id,mode)=>exec(bin,[id,'http://127.0.0.1:'+server.address().port,mode],{cwd,timeout:25000});
    const profile=randomUUID(),other=randomUUID();
    try{
      await run(profile,'write');
      console.log((await run(profile,'read')).stdout.trim());
      console.log((await run(other,'isolated')).stdout.trim());
    }finally{
      await run(profile,'remove');
      await run(other,'remove');
    }
  }finally{
    server.close();
    fs.rmSync(dir,{recursive:true,force:true});
  }
});
