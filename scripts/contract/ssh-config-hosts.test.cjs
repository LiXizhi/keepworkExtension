const {test} = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const h = require('./harness.cjs');

test('SSH host suggestions are on demand and cannot be discovered through the relay', async t => {
  const server = await h.startRust({requireAuth: true});
  t.after(() => server.stop());
  const token = fs.readFileSync(path.join(server.home, '.keepwork-mcp', 'token'), 'utf8').trim();
  const post = async (body, status = 200) => {
    const response = await fetch(server.base + '/ssh-files', {
      method: 'POST',
      headers: {origin: 'https://keepwork.com', 'content-type': 'application/json', authorization: 'Bearer ' + token},
      body: JSON.stringify({owner: 'fixture-owner', ...body}),
    });
    assert.equal(response.status, status);
    assert.equal(response.headers.get('cache-control'), 'no-store');
    return response.json();
  };
  const discover = {action: 'ssh-config-hosts'};
  const directory = path.join(server.home, '.ssh');
  fs.mkdirSync(directory, {mode: 0o700, recursive: true});
  assert.deepEqual((await post(discover)).hosts, []);
  fs.writeFileSync(path.join(directory, 'config'), [
    'Host studio',
    '    HostName studio.invalid',
    '    Port 2222',
    '    User reader',
    '    IdentityFile ~/.ssh/fixture',
    'Host via-jump',
    '    ProxyJump studio',
    'Host *',
    '    ForwardAgent yes',
  ].join('\n'), {mode: 0o600});
  const saved = await post({action: 'profiles'});
  assert.equal(saved.sshConfigApi, 'hosts-v1');
  assert.equal(saved.hosts, undefined);
  const discovered = await post(discover);
  // OpenSSH configs can retain forward slashes on Windows.
  const hosts = discovered.hosts.map(host => ({ ...host, identityFile: path.normalize(host.identityFile) }));
  assert.deepEqual({ ...discovered, hosts }, {
    hosts: [{name:'studio', host:'studio.invalid', port:2222, user:'reader', identityFile:path.join(directory, 'fixture')}],
    partial: true,
  });
  assert.deepEqual((await post({action:'profiles'})).profiles, []);
  const relay = {action:'rpc', relay:true, actor:'fixture-user', binding:'peer', consent:true};
  assert.deepEqual(await post({...relay, method:'catalog'}), {profiles:[]});
  assert.equal((await post({...relay, method:discover.action}, 400)).error, 'unsupported-operation');
});
