// Adapt the local MCP loopback fetch contract to the mobile in-process
// transport. Native code independently checks the sending document and frame.
(() => {
  const cfg = window.__BAIFAN_MOBILE_BRIDGE__ || {};
  const expectedOrigin = typeof cfg.origin === 'string' && cfg.origin ? cfg.origin : '';
  const expectedPath = typeof cfg.pathname === 'string' ? cfg.pathname.replace(/\/$/, '') : '';
  const mcpPort = Number.isInteger(cfg.mcpPort) && cfg.mcpPort > 0 ? cfg.mcpPort : 8089;
  const serviceName = typeof cfg.serviceName === 'string' && cfg.serviceName ? cfg.serviceName : 'keepwork-mcp';
  const runtimeProduct = typeof cfg.runtimeProduct === 'string' && cfg.runtimeProduct ? cfg.runtimeProduct : 'keepwork-mcp-runtime';
  const trusted = () => {
    if (window !== window.top || !expectedOrigin) return false;
    const currentPath = location.pathname.replace(/\/$/, '');
    return location.origin === expectedOrigin && currentPath === expectedPath;
  };
  if (!trusted() || window.fetch.keepworkMobile) return;
  const original = window.fetch.bind(window);
  const send = json => window.keepworkMobileRpcRequest
    ? window.keepworkMobileRpcRequest(json)
    : window.webkit.messageHandlers.keepworkMobileRpc.postMessage(json);
  const reply = (value, status = 200) => new Response(value == null ? null : JSON.stringify(value),
    {status, headers:{'Content-Type':'application/json'}});
  async function tool(name, args) {
    const rpc = {jsonrpc:'2.0',id:crypto.randomUUID(),method:'tools/call',params:{name,arguments:args}};
    const packet = JSON.parse(await send(JSON.stringify(rpc)));
    const text = packet.result?.content?.[0]?.text;
    if (packet.error || packet.result?.isError || typeof text !== 'string') {
      throw new Error(packet.error?.message || text || 'Workspace request failed');
    }
    return text;
  }
  // The web client uses a virtual absolute root. Never pass a web-provided
  // filesystem root to native code.
  async function workspace(req, url) {
    const root = url.searchParams.get('root');
    const path = url.searchParams.get('path') || '';
    if (url.pathname === '/exists' && req.method === 'GET') {
      const present = path === '/workspace';
      return reply({ok:true,exists:present,isDirectory:present,resolved:present?path:null});
    }
    if (root !== '/workspace') return reply({ok:false,error:'Unknown mobile workspace'},403);
    try {
      if (url.pathname === '/fs/list' && req.method === 'GET') {
        const names = JSON.parse(await tool('workspace_list',{path}));
        const entries = names.map(name => name.endsWith('/') ? {name:name.slice(0,-1),kind:'directory'} : {name,kind:'file'});
        const max = Math.max(1, Math.min(10000, Number(url.searchParams.get('max')) || 1000));
        return reply({ok:true,entries:entries.slice(0,max),truncated:entries.length>max});
      }
      if (url.pathname === '/fs/file' && req.method === 'GET') {
        return new Response(await tool('read_file',{path}),{headers:{'Content-Type':'text/plain; charset=utf-8'}});
      }
      if (url.pathname === '/fs/file' && req.method === 'PUT') {
        await tool('write_file',{path,content:await req.text()}); return reply({ok:true});
      }
      return reply({ok:false,error:'Unsupported mobile file operation'},405);
    } catch (e) {
      return reply({ok:false,error:e.message},/not found|no such file/i.test(e.message)?404:400);
    }
  }
  async function fetchMobile(input, init) {
    const raw = input instanceof Request ? input.url : String(input);
    const target = new URL(raw, location.href);
    if (!trusted() || ![`http://localhost:${mcpPort}`, `http://127.0.0.1:${mcpPort}`].includes(target.origin) ||
        target.username || target.password) return original(input, init);
    // Chromium versions disagree on the loopback enum. This request is
    // handled in-process, so the browser network address-space hint is unused.
    const options = {...init};
    delete options.targetAddressSpace;
    const req = new Request(input, options);
    if (req.signal.aborted) throw new DOMException('Aborted','AbortError');
    if (req.method === 'GET' && target.pathname === '/health') {
      const result = JSON.parse(await send(JSON.stringify({jsonrpc:'2.0',id:'health',method:'initialize',params:{protocolVersion:'2025-03-26',capabilities:{},clientInfo:{name:'Baifan Chat',version:'1'}}})));
      if (!result.result?.serverInfo) return reply({ok:false},503);
      return reply({ok:true,name:serviceName,version:result.result.serverInfo.version,runtimeVersion:result.result.serverInfo.version,fsApi:'workspace',runtimeEngine:'rust',runtimeProduct,port:mcpPort});
    }
    if (['/exists','/fs/list','/fs/file'].includes(target.pathname)) return workspace(req,target);
    if (target.pathname !== '/mcp') return reply({error:'Unsupported mobile endpoint'},404);
    if (req.method !== 'POST') return reply(null,405);
    const response = await send(await req.text());
    if (!response) return reply(null,202);
    return reply(JSON.parse(response));
  }
  fetchMobile.keepworkMobile = true;
  window.fetch = fetchMobile;
})();
