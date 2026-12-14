'use strict';

const fs = require('node:fs');
const path = require('node:path');

const REPO_ROOT = path.resolve(__dirname, '../..');
const DEFAULT_CONFIG_PATH = path.join(REPO_ROOT, 'brand.config.json');
const BAIFAN_CONFIG_PATH = path.join(REPO_ROOT, 'brand.baifan.config.json');

function assertNonEmptyString(value, field) {
  if (typeof value !== 'string' || !value.trim()) {
    throw new Error(`brand.config.json: "${field}" must be a non-empty string`);
  }
  return value.trim();
}

function assertHttpsUrl(raw, field, { allowPath = true, allowQuery = false } = {}) {
  const value = assertNonEmptyString(raw, field);
  let url;
  try {
    url = new URL(value);
  } catch {
    throw new Error(`brand.config.json: "${field}" is not a valid URL: ${value}`);
  }
  if (url.protocol !== 'https:') {
    throw new Error(`brand.config.json: "${field}" must use https://`);
  }
  if (url.username || url.password || url.hash) {
    throw new Error(`brand.config.json: "${field}" must not include credentials or fragment`);
  }
  if (!allowQuery && url.search) {
    throw new Error(`brand.config.json: "${field}" must not include a query string`);
  }
  if (!allowPath && url.pathname !== '/' && url.pathname !== '') {
    throw new Error(`brand.config.json: "${field}" must be a pure origin without path`);
  }
  if (url.hostname.includes('*')) {
    throw new Error(`brand.config.json: "${field}" must not contain wildcards`);
  }
  return url;
}

function assertWssUrl(raw, field) {
  const value = assertNonEmptyString(raw, field);
  let url;
  try {
    url = new URL(value);
  } catch {
    throw new Error(`brand.config.json: "${field}" is not a valid WebSocket URL`);
  }
  if (url.protocol !== 'wss:') {
    throw new Error(`brand.config.json: "${field}" must use wss://`);
  }
  if (url.username || url.password || url.hash) {
    throw new Error(`brand.config.json: "${field}" must not include credentials or fragment`);
  }
  return url;
}

function assertPort(value, field) {
  if (!Number.isInteger(value) || value < 1024 || value > 65535) {
    throw new Error(`brand.config.json: "${field}" must be an integer port between 1024 and 65535`);
  }
  return value;
}

function validateBrandConfig(raw) {
  if (!raw || typeof raw !== 'object') {
    throw new Error('brand.config.json: expected a JSON object');
  }
  if (raw.schemaVersion !== 1) {
    throw new Error(`brand.config.json: unsupported schemaVersion ${raw.schemaVersion}`);
  }

  const brand = raw.brand || {};
  assertNonEmptyString(brand.id, 'brand.id');
  assertNonEmptyString(brand.displayName, 'brand.displayName');
  if (brand.displayNameEn !== undefined) {
    assertNonEmptyString(brand.displayNameEn, 'brand.displayNameEn');
  }
  assertNonEmptyString(brand.trayTitle, 'brand.trayTitle');
  if (brand.hideOriginInUi !== undefined && typeof brand.hideOriginInUi !== 'boolean') {
    throw new Error('brand.config.json: "brand.hideOriginInUi" must be a boolean');
  }
  assertNonEmptyString(brand.desktopIdentifier, 'brand.desktopIdentifier');
  assertNonEmptyString(brand.androidApplicationId, 'brand.androidApplicationId');
  assertNonEmptyString(brand.iosBundleId, 'brand.iosBundleId');
  assertNonEmptyString(brand.iosWidgetBundleId, 'brand.iosWidgetBundleId');
  const scheme = assertNonEmptyString(brand.urlScheme, 'brand.urlScheme');
  if (!/^[a-z][a-z0-9+.-]{1,31}$/.test(scheme)) {
    throw new Error(`brand.config.json: invalid brand.urlScheme "${scheme}"`);
  }
  assertNonEmptyString(brand.desktopProfileDir, 'brand.desktopProfileDir');
  assertNonEmptyString(brand.desktopProfileDirDev, 'brand.desktopProfileDirDev');

  const web = raw.web || {};
  const chatUrl = assertHttpsUrl(web.chatEntryUrl, 'web.chatEntryUrl');
  if (!Array.isArray(web.allowedOrigins) || web.allowedOrigins.length === 0) {
    throw new Error('brand.config.json: "web.allowedOrigins" must be a non-empty array');
  }
  const webOrigins = web.allowedOrigins.map((entry, idx) =>
    assertHttpsUrl(entry, `web.allowedOrigins[${idx}]`, { allowPath: false }).origin
  );
  if (!webOrigins.includes(chatUrl.origin)) {
    throw new Error('brand.config.json: "web.allowedOrigins" must include the origin of web.chatEntryUrl');
  }
  if (!Array.isArray(web.authPopupPaths)) {
    throw new Error('brand.config.json: "web.authPopupPaths" must be an array');
  }
  for (const [idx, p] of web.authPopupPaths.entries()) {
    const clean = assertNonEmptyString(p, `web.authPopupPaths[${idx}]`);
    if (!clean.startsWith('/')) {
      throw new Error(`brand.config.json: "web.authPopupPaths[${idx}]" must start with "/"`);
    }
  }
  if (!Array.isArray(web.authPopupHosts)) {
    throw new Error('brand.config.json: "web.authPopupHosts" must be an array');
  }
  for (const [idx, h] of web.authPopupHosts.entries()) {
    const clean = assertNonEmptyString(h, `web.authPopupHosts[${idx}]`);
    if (clean.includes('*') || clean.includes('/') || clean.includes(':')) {
      throw new Error(`brand.config.json: invalid host in web.authPopupHosts[${idx}]: "${clean}"`);
    }
  }

  const api = raw.api || {};
  const apiBase = assertHttpsUrl(api.defaultBaseUrl, 'api.defaultBaseUrl');
  if (!Array.isArray(api.allowedOrigins) || api.allowedOrigins.length === 0) {
    throw new Error('brand.config.json: "api.allowedOrigins" must be a non-empty array');
  }
  const apiOrigins = api.allowedOrigins.map((entry, idx) =>
    assertHttpsUrl(entry, `api.allowedOrigins[${idx}]`, { allowPath: false }).origin
  );
  if (!apiOrigins.includes(apiBase.origin)) {
    throw new Error('brand.config.json: "api.allowedOrigins" must include the origin of api.defaultBaseUrl');
  }
  assertNonEmptyString(api.defaultModel, 'api.defaultModel');
  if (!['openai', 'keepwork'].includes(api.modelProtocol)) {
    throw new Error(`brand.config.json: "api.modelProtocol" must be "openai" or "keepwork"`);
  }

  const cdn = raw.cdn || {};
  assertHttpsUrl(cdn.origin, 'cdn.origin', { allowPath: false });
  assertHttpsUrl(cdn.desktopFeedBase, 'cdn.desktopFeedBase');
  assertHttpsUrl(cdn.mcpRustFeedBase, 'cdn.mcpRustFeedBase');
  assertHttpsUrl(cdn.mcpNodeFeedBase, 'cdn.mcpNodeFeedBase');
  assertHttpsUrl(cdn.appIconConfigUrl, 'cdn.appIconConfigUrl');
  assertHttpsUrl(cdn.xtermBaseUrl, 'cdn.xtermBaseUrl');
  assertHttpsUrl(cdn.petAssetsManifestUrl, 'cdn.petAssetsManifestUrl');
  if (typeof cdn.petAssetsPublicKeySpki !== 'string') {
    throw new Error('brand.config.json: "cdn.petAssetsPublicKeySpki" must be a string');
  }

  const updates = raw.updates || {};
  if (typeof updates.desktopAutoUpdateEnabled !== 'boolean') {
    throw new Error('brand.config.json: "updates.desktopAutoUpdateEnabled" must be a boolean');
  }
  if (updates.desktopManualDownloadUrl !== undefined) {
    if (typeof updates.desktopManualDownloadUrl !== 'string') {
      throw new Error('brand.config.json: "updates.desktopManualDownloadUrl" must be a string');
    }
    if (updates.desktopManualDownloadUrl.trim()) {
      assertHttpsUrl(updates.desktopManualDownloadUrl, 'updates.desktopManualDownloadUrl');
    }
  }

  const speech = raw.speech || {};
  assertWssUrl(speech.endpoint, 'speech.endpoint');
  if (speech.realtime !== undefined) {
    if (!speech.realtime || typeof speech.realtime !== 'object' || Array.isArray(speech.realtime)) {
      throw new Error('brand.config.json: "speech.realtime" must be a JSON object');
    }
    const rt = speech.realtime;
    assertNonEmptyString(rt.provider, 'speech.realtime.provider');
    const protocol = assertNonEmptyString(rt.protocol, 'speech.realtime.protocol');
    if (!['doubao-s2s3', 'openai-realtime'].includes(protocol)) {
      throw new Error(`brand.config.json: unsupported speech.realtime.protocol "${protocol}"`);
    }
    assertHttpsUrl(rt.ticketBaseUrl, 'speech.realtime.ticketBaseUrl');
    for (const key of ['startPath', 'stopPath']) {
      const p = assertNonEmptyString(rt[key], `speech.realtime.${key}`);
      if (!p.startsWith('/') || /[\s?#]/.test(p)) {
        throw new Error(`brand.config.json: "speech.realtime.${key}" must start with "/" without spaces, query or fragment`);
      }
    }
    assertWssUrl(rt.wsUrl, 'speech.realtime.wsUrl');
    assertNonEmptyString(rt.defaultVoice, 'speech.realtime.defaultVoice');
    if (!Number.isInteger(rt.idleSilenceWarnSecs) || rt.idleSilenceWarnSecs < 10 || rt.idleSilenceWarnSecs > 3600) {
      throw new Error('brand.config.json: "speech.realtime.idleSilenceWarnSecs" must be an integer between 10 and 3600');
    }
    if (!Number.isInteger(rt.idleSilencePauseSecs) || rt.idleSilencePauseSecs <= rt.idleSilenceWarnSecs || rt.idleSilencePauseSecs > 3600) {
      throw new Error('brand.config.json: "speech.realtime.idleSilencePauseSecs" must be an integer greater than idleSilenceWarnSecs and <= 3600');
    }
    if (!Number.isInteger(rt.maxSessionMins) || rt.maxSessionMins < 1 || rt.maxSessionMins > 240) {
      throw new Error('brand.config.json: "speech.realtime.maxSessionMins" must be an integer between 1 and 240');
    }
  }

  const local = raw.local || {};
  const mcpPort = assertPort(local.mcpPort, 'local.mcpPort');
  const localModelPort = assertPort(local.localModelPort, 'local.localModelPort');
  if (mcpPort === localModelPort) {
    throw new Error('brand.config.json: "local.mcpPort" and "local.localModelPort" must differ');
  }
  const homeDir = assertNonEmptyString(local.mcpHomeDirName, 'local.mcpHomeDirName');
  if (homeDir.includes('/') || homeDir.includes('\\') || homeDir === '.' || homeDir === '..') {
    throw new Error(`brand.config.json: invalid local.mcpHomeDirName "${homeDir}"`);
  }
  assertNonEmptyString(local.mcpServiceName, 'local.mcpServiceName');
  assertNonEmptyString(local.mcpRuntimeProduct, 'local.mcpRuntimeProduct');
  assertNonEmptyString(local.desktopClientProduct, 'local.desktopClientProduct');
  assertNonEmptyString(local.localModelServiceName, 'local.localModelServiceName');
  const mdns = assertNonEmptyString(local.mdnsServiceType, 'local.mdnsServiceType');
  if (!/^_[a-z0-9-]+\._tcp$/.test(mdns)) {
    throw new Error(`brand.config.json: invalid local.mdnsServiceType "${mdns}"`);
  }
  assertNonEmptyString(local.relayLaunchdLabel, 'local.relayLaunchdLabel');
  assertNonEmptyString(local.mcpLaunchdLabel, 'local.mcpLaunchdLabel');
  assertNonEmptyString(local.iosKeychainService, 'local.iosKeychainService');

  return raw;
}

function loadBrandConfig(configPath) {
  const envOverride = process.env.BAIFAN_BRAND_CONFIG;
  const chosen = configPath || (envOverride && envOverride.trim()) || DEFAULT_CONFIG_PATH;
  const resolved = path.resolve(chosen);
  const parsed = JSON.parse(fs.readFileSync(resolved, 'utf8'));
  return validateBrandConfig(parsed);
}

module.exports = {
  REPO_ROOT,
  DEFAULT_CONFIG_PATH,
  BAIFAN_CONFIG_PATH,
  validateBrandConfig,
  loadBrandConfig,
};
