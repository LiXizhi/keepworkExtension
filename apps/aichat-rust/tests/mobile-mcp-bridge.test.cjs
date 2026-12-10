const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');
const path = require('node:path');
const source = fs.readFileSync(path.join(__dirname, '../src/mobileMcpBridge.js'), 'utf8');
const base = 'http://127.0.0.1:8089';
function setup(page, inner = false) {
  class LegacyRequest extends Request {
    constructor(input, options) {
      if (options?.targetAddressSpace === 'loopback') throw new TypeError('Unsupported address space');
      super(input,options);
    }
  }
  const context = {URL,Request:LegacyRequest,Response,DOMException,crypto:require('node:crypto').webcrypto,location:new URL(page),fetch:async()=>new Response('browser')};
  context.window = context;context.top = inner ? {} : context;
  const calls = [];
  context.keepworkMobileRpcRequest = async body => {
    const rpc = JSON.parse(body);calls.push(rpc);
    const result = rpc.method === 'initialize' ? {serverInfo:{name:'keepwork-mcp-mobile',version:'0.1.0'}} :
      {content:[{text:rpc.params.name === 'workspace_list' ? '["nested/","note.txt"]' : '文件内容'}]};
    return JSON.stringify({jsonrpc:'2.0',id:rpc.id,result});
  };
  vm.runInNewContext(source,context);
  return {context,calls};
}
test('Chat discovers the mobile Rust host and accesses its virtual workspace',async()=>{
  const {context,calls}=setup('https://keepwork.com/chat');
  const get=(url,init)=>context.fetch(base+url,init);
  assert.equal((await (await get('/health',{targetAddressSpace:'loopback'})).json()).name,'keepwork-mcp');
  assert.equal((await (await get('/exists?path=/workspace')).json()).isDirectory,true);
  assert.deepEqual((await (await get('/fs/list?root=/workspace')).json()).entries,[{name:'nested',kind:'directory'},{name:'note.txt',kind:'file'}]);
  assert.equal(await (await get('/fs/file?root=/workspace&path=note.txt')).text(),'文件内容');
  await get('/fs/file?root=/workspace&path=note.txt',{method:'PUT',body:'写入'});
  assert.deepEqual(calls.at(-1).params,{name:'write_file',arguments:{path:'note.txt',content:'写入'}});
  assert.equal((await get('/fs/file?root=/elsewhere&path=x')).status,403);
});
test('other origins, paths and embedded frames retain the browser transport',async()=>{
  for(const [page,frame] of [['https://keepwork.com/chat',true],['https://keepwork.com/other',false],['https://example.org/chat',false]]){
    const {context,calls}=setup(page,frame);
    assert.equal(await (await context.fetch(base+'/mcp')).text(),'browser');
    assert.equal(calls.length,0);
  }
});
