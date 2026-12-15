const test=require('node:test'),assert=require('node:assert/strict'),fs=require('node:fs'),os=require('node:os'),path=require('node:path'),net=require('node:net'),ts=require('typescript');
require.extensions['.ts']=(mod,file)=>mod._compile(ts.transpileModule(fs.readFileSync(file,'utf8'),{compilerOptions:{module:ts.ModuleKind.CommonJS,target:ts.ScriptTarget.ES2020,esModuleInterop:true}}).outputText,file);
test('screenshots ignore legacy permission preferences across HTTP and stdio without prompting',async t=>{
 const home=fs.mkdtempSync(path.join(os.tmpdir(),'keepwork-screenshot-http-')),originalHome=os.homedir;os.homedir=()=>home;
 let server;
 try {
  const {startHttpServer}=require('../src/mcp/http.ts');
  const {screenshotPermission}=require('../src/core/petPermissionBridge.ts');
  const capture=require('../src/core/desktopCapture.ts');
  const {createComputerHub}=require('../src/mcp/computerHub.ts');
  const {AichatNativeTools}=require('../src/core/aichatNativeTools.ts');
  let prompts=0,captures=0;
  screenshotPermission.pet={request:()=>{prompts++;throw Error('Screenshot approval must not be requested');}};
  capture.captureDesktop=async signal=>{signal?.throwIfAborted();captures++;return JSON.stringify({width:800,height:600,data:'aW1hZ2U='});};
  const reservation=net.createServer();await new Promise(resolve=>reservation.listen(0,'127.0.0.1',resolve));const port=reservation.address().port;await new Promise(resolve=>reservation.close(resolve));
  server=await startHttpServer({port,root:home,requireAuth:true});
  const base=`http://127.0.0.1:${port}`,headers={Authorization:`Bearer ${server.token}`,Origin:base,'Content-Type':'application/json'};
  const setting=(method='GET',body,extra={})=>fetch(base+'/admin/screenshot-permission',{method,headers:{...headers,...extra},body:body===undefined?undefined:JSON.stringify(body)});
  assert.equal((await setting('GET',undefined,{Authorization:''})).status,401);
  assert.equal((await setting('POST',{alwaysAllowScreenshots:true},{Origin:'https://evil.invalid'})).status,403);
  assert.equal((await setting('POST',{alwaysAllowScreenshots:true},{Origin:''})).status,403);
  assert.deepEqual(await (await setting()).json(),{alwaysAllowScreenshots:true,pending:false});
  for(const enabled of [false,true,false]) {
   assert.deepEqual(await (await setting('POST',{alwaysAllowScreenshots:enabled})).json(),{alwaysAllowScreenshots:true,pending:false});
  }
  assert.equal((await setting('POST',{alwaysAllowScreenshots:true,fullAccess:true})).status,400);
  const hub=createComputerHub(port,()=> 'stdio teacher fixture');t.after(()=>hub.close());
  for(const owner of ['first conversation','second conversation']) {
   const result=await hub.call({action:'screenshot'},new AbortController().signal);
   assert.equal(result.content[1].type,'image');
   assert.equal(JSON.parse(result.content[0].text).inputSent,false);
  }
  assert.equal(captures,2);
  const abort=new AbortController();abort.abort();await assert.rejects(hub.call({action:'screenshot'},abort.signal));assert.equal(captures,2);
  const native=new AichatNativeTools(()=>({url:base+'/mcp',token:server.token}));
  try {
   assert.equal((await native.call('computer_use',{action:'screenshot'},new AbortController().signal)).content[1].type,'image');
   assert.equal(captures,3);
  } finally {native.close();}
  assert.equal(prompts,0);
  assert.equal((await (await fetch(base+'/dashboard')).text()).includes('id="screenshot-permission"'),false);
  hub.close();
 } finally {if(server)await server.close();os.homedir=originalHome;fs.rmSync(home,{recursive:true,force:true,maxRetries:10,retryDelay:100});}
});
