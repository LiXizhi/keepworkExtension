'use strict';

const test = require('node:test');
const assert = require('node:assert/strict');
const { loadBrandConfig, validateBrandConfig } = require('./lib/brand-config.cjs');

test('brand.config.json loads and satisfies isolation invariants', () => {
  const cfg = loadBrandConfig();
  assert.equal(cfg.schemaVersion, 1);
  assert.equal(cfg.brand.id, 'baifan');
  assert.equal(cfg.api.modelProtocol, 'openai');
  assert.notEqual(cfg.local.mcpPort, 8089, 'Baifan MCP port must stay isolated from Keepwork 8089');
  assert.notEqual(cfg.local.mcpHomeDirName, '.keepwork-mcp', 'Baifan home dir must stay isolated');
  assert.equal(cfg.local.mcpPort, 18099);
  assert.equal(cfg.local.localModelPort, 18199);
  assert.equal(cfg.local.mdnsServiceType, '_baifan-relay._tcp');
});

test('validateBrandConfig rejects wildcard origins, credentials, and HTTP prod URLs', () => {
  const base = loadBrandConfig();

  const withWildcard = structuredClone(base);
  withWildcard.web.allowedOrigins = ['https://*.baifan.app'];
  assert.throws(() => validateBrandConfig(withWildcard), /wildcards|valid URL/);

  const withHttp = structuredClone(base);
  withHttp.api.defaultBaseUrl = 'http://api.baifan.app/v1';
  assert.throws(() => validateBrandConfig(withHttp), /https:\/\//);

  const withCreds = structuredClone(base);
  withCreds.web.chatEntryUrl = 'https://user:pass@chat.baifan.app';
  assert.throws(() => validateBrandConfig(withCreds), /credentials/);

  const samePorts = structuredClone(base);
  samePorts.local.localModelPort = samePorts.local.mcpPort;
  assert.throws(() => validateBrandConfig(samePorts), /must differ/);

  const badMdns = structuredClone(base);
  badMdns.local.mdnsServiceType = 'bad-service';
  assert.throws(() => validateBrandConfig(badMdns), /mdnsServiceType/);
});
