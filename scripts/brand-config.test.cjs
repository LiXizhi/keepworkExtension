'use strict';

const test = require('node:test');
const assert = require('node:assert/strict');
const {
  BAIFAN_CONFIG_PATH,
  loadBrandConfig,
  validateBrandConfig,
} = require('./lib/brand-config.cjs');

test('brand.config.json loads and satisfies v0.1 Keepwork transition defaults', () => {
  const cfg = loadBrandConfig();
  assert.equal(cfg.schemaVersion, 1);
  assert.equal(cfg.brand.id, 'baifan');
  assert.equal(cfg.brand.displayName, '白饭军团');
  assert.equal(cfg.brand.displayNameEn, 'Baifan');
  assert.equal(cfg.brand.hideOriginInUi, true);
  assert.equal(cfg.web.chatEntryUrl, 'https://keepwork.com/chat');
  assert.equal(cfg.api.defaultBaseUrl, 'https://api.keepwork.com/core/v0');
  assert.equal(cfg.api.modelProtocol, 'keepwork');
  assert.equal(cfg.cdn.origin, 'https://cdn.keepwork.com');
  assert.equal(cfg.cdn.desktopFeedBase, 'https://cdn.keepwork.com/keepwork/aichat-rust');
  assert.equal(cfg.cdn.mcpRustFeedBase, 'https://cdn.keepwork.com/keepwork/mcp-stable-rs');
  assert.equal(cfg.cdn.mcpNodeFeedBase, 'https://cdn.keepwork.com/keepwork/mcp-stable');
  assert.equal(cfg.cdn.appIconConfigUrl, 'https://cdn.keepwork.com/keepwork/baifan/app-icon.json');
  assert.equal(cfg.updates.desktopAutoUpdateEnabled, false);
  assert.equal(cfg.speech.endpoint, 'wss://speechrtc.keepwork.com/speech?asr_format=pcm&asr_rate=16000');
  assert.equal(cfg.speech.realtime.provider, 'keepwork-doubao-s2s3');
  assert.equal(cfg.speech.realtime.protocol, 'doubao-s2s3');
  assert.equal(cfg.speech.realtime.ticketBaseUrl, 'https://api.keepwork.com/core/v0');
  assert.equal(cfg.speech.realtime.startPath, '/gpt/voiceChat/start');
  assert.equal(cfg.speech.realtime.stopPath, '/gpt/voiceChat/stop');
  assert.equal(cfg.speech.realtime.wsUrl, 'wss://speechrtc.keepwork.com/voice/v1/realtime');
  assert.equal(cfg.speech.realtime.idleSilenceWarnSecs, 120);
  assert.equal(cfg.speech.realtime.idleSilencePauseSecs, 180);
  assert.equal(cfg.speech.realtime.maxSessionMins, 30);
  assert.equal(cfg.local.mcpPort, 8089);
  assert.equal(cfg.local.localModelPort, 18089);
  assert.equal(cfg.local.mcpHomeDirName, '.keepwork-mcp');
  assert.equal(cfg.local.mcpServiceName, 'keepwork-mcp');
  assert.equal(cfg.local.mcpRuntimeProduct, 'keepwork-mcp-runtime');
  assert.equal(cfg.local.mdnsServiceType, '_baifan-relay._tcp');
});

test('validateBrandConfig rejects wildcard origins, credentials, HTTP prod URLs, and invalid update settings', () => {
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

  const badAutoUpdate = structuredClone(base);
  badAutoUpdate.updates.desktopAutoUpdateEnabled = 'false';
  assert.throws(() => validateBrandConfig(badAutoUpdate), /desktopAutoUpdateEnabled/);

  const badManualUrl = structuredClone(base);
  badManualUrl.updates.desktopManualDownloadUrl = 'http://cdn.baifan.app/download';
  assert.throws(() => validateBrandConfig(badManualUrl), /https:\/\//);

  const badRealtimeWs = structuredClone(base);
  badRealtimeWs.speech.realtime.wsUrl = 'ws://rtc.baifan.app/voice/v1/realtime';
  assert.throws(() => validateBrandConfig(badRealtimeWs), /wss:\/\//);

  const badSilenceOrder = structuredClone(base);
  badSilenceOrder.speech.realtime.idleSilencePauseSecs = badSilenceOrder.speech.realtime.idleSilenceWarnSecs;
  assert.throws(() => validateBrandConfig(badSilenceOrder), /idleSilencePauseSecs/);

  const badStartPath = structuredClone(base);
  badStartPath.speech.realtime.startPath = 'voice/start';
  assert.throws(() => validateBrandConfig(badStartPath), /startPath/);
});

test('brand.baifan.config.json satisfies standalone fan control-plane profile with zero Keepwork domains', () => {
  const cfg = loadBrandConfig(BAIFAN_CONFIG_PATH);
  assert.equal(cfg.brand.id, 'baifan');
  assert.equal(cfg.api.defaultBaseUrl, 'https://api.baifan.app/v1');
  assert.equal(cfg.api.modelProtocol, 'openai');
  assert.equal(cfg.cdn.origin, 'https://cdn.baifan.app');
  assert.equal(cfg.speech.endpoint, 'wss://rtc.baifan.app/speech?asr_format=pcm&asr_rate=16000');
  assert.equal(cfg.speech.realtime.provider, 'baifan-realtime-v1');
  assert.equal(cfg.speech.realtime.ticketBaseUrl, 'https://api.baifan.app/v1');
  assert.equal(cfg.speech.realtime.startPath, '/voice/realtime/start');
  assert.equal(cfg.speech.realtime.stopPath, '/voice/realtime/stop');
  assert.equal(cfg.speech.realtime.wsUrl, 'wss://rtc.baifan.app/voice/v1/realtime');
  assert.equal(cfg.local.mcpPort, 18099);
  assert.equal(cfg.local.mcpHomeDirName, '.baifan-mcp');
  assert.equal(JSON.stringify(cfg).includes('keepwork.com'), false);
});
