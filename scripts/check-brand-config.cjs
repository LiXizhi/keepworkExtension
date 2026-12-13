#!/usr/bin/env node
'use strict';

/**
 * Guardrail check for the 5 Baifan mainline apps + shared mobile-rust core.
 * Ensures brand.config.json is valid and that runtime source files no longer
 * hardcode legacy Keepwork domains, ports, mDNS types, or home directories.
 */

const fs = require('node:fs');
const path = require('node:path');
const { REPO_ROOT, loadBrandConfig } = require('./lib/brand-config.cjs');

const MAINLINE_SCAN_DIRS = [
  'apps/mcp-rust/crates/keepwork-mcp/src',
  'apps/aichat-rust/src',
  'apps/aichat-rust/src-tauri/src',
  'apps/ai-pet-mobile-rust/src',
  'apps/ai-pet-android/cloud/src/main/java',
  'apps/ai-pet-ios/App',
  'apps/ai-pet-ios/Shared',
  'apps/ai-pet-ios/Sources',
  'apps/mobile-relay/src',
  'assets/app-icons',
];

const IGNORE_FILE_RE = /(?:^|\/)(?:.*_tests\.rs|.*test.*\.cjs|.*test.*\.rs|tests\.rs|startup_smoke\.rs|desktop_smoke\.rs|desktop_smoke_.*\.rs|.*Tests\.swift|CheckRunner\.swift|remote-config\.example\.json|README\.md)$/;

const FORBIDDEN_PATTERNS = [
  { id: 'keepwork-web', regex: /https?:\/\/(?:www\.)?keepwork\.com/ },
  { id: 'keepwork-api', regex: /https?:\/\/api\.keepwork\.com/ },
  { id: 'keepwork-dev-api', regex: /api-dev\.kp-para\.cn/ },
  { id: 'keepwork-cdn', regex: /https?:\/\/cdn\.keepwork\.com/ },
  { id: 'keepwork-speech', regex: /wss?:\/\/speechrtc\.keepwork\.com/ },
  { id: 'keepwork-mdns', regex: /_keepwork-relay\._tcp/ },
  { id: 'keepwork-home', regex: /["']\.keepwork-mcp["']/ },
  { id: 'keepwork-scheme', regex: /keepwork-(?:secondbrain|extension):\/\// },
];

function stripRustCfgTest(source) {
  // Only strip inline `#[cfg(test)]\nmod tests { ... }` blocks at the end of files,
  // never external declarations like `#[cfg(test)]\nmod cache_tests;`.
  const match = /#\[cfg\(test\)\]\s*(?:pub(?:\([^)]*\))?\s+)?mod\s+[a-zA-Z0-9_]+\s*\{/.exec(source);
  return match ? source.slice(0, match.index) : source;
}

function walkFiles(dir, out = []) {
  if (!fs.existsSync(dir)) return out;
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      if (['target', 'node_modules', 'build', 'dist', '.git'].includes(entry.name)) continue;
      walkFiles(full, out);
    } else if (entry.isFile()) {
      if (/\.(rs|ts|js|cjs|mjs|java|swift|m|h|json|plist|xcconfig)$/.test(entry.name)) {
        out.push(full);
      }
    }
  }
  return out;
}

function scanMainline(repoRoot = REPO_ROOT) {
  const findings = [];
  for (const relDir of MAINLINE_SCAN_DIRS) {
    const absDir = path.join(repoRoot, relDir);
    for (const file of walkFiles(absDir)) {
      const rel = path.relative(repoRoot, file).split(path.sep).join('/');
      if (IGNORE_FILE_RE.test(rel)) continue;
      let content = fs.readFileSync(file, 'utf8');
      if (rel.endsWith('.rs')) {
        content = stripRustCfgTest(content);
      }
      const lines = content.split('\n');
      for (let i = 0; i < lines.length; i++) {
        const line = lines[i];
        const trimmed = line.trim();
        if (trimmed.startsWith('//') || trimmed.startsWith('*') || trimmed.startsWith('///') || trimmed.startsWith('//!')) {
          continue;
        }
        for (const rule of FORBIDDEN_PATTERNS) {
          if (rule.regex.test(line)) {
            findings.push({ file: rel, line: i + 1, rule: rule.id, text: trimmed.slice(0, 140) });
          }
        }
      }
    }
  }
  return findings;
}

function main() {
  const cfg = loadBrandConfig();
  const findings = scanMainline();
  if (findings.length > 0) {
    console.error(`[check-brand-config] Found ${findings.length} hardcoded Keepwork reference(s) in mainline apps:`);
    for (const f of findings) {
      console.error(`  - ${f.file}:${f.line} [${f.rule}] ${f.text}`);
    }
    process.exit(1);
  }
  console.log(
    `[check-brand-config] OK — brand="${cfg.brand.id}" (${cfg.brand.displayName}), chat=${cfg.web.chatEntryUrl}, api=${cfg.api.defaultBaseUrl}, mcpPort=${cfg.local.mcpPort}, home=${cfg.local.mcpHomeDirName}`
  );
}

if (require.main === module) {
  main();
}

module.exports = { scanMainline, stripRustCfgTest };
