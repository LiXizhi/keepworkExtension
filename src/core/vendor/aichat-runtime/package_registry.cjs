"use strict";
Object.defineProperty(exports, "__esModule", { value: true });
exports.compareContributionOrder = compareContributionOrder;
exports.createRegistry = createRegistry;
const profile_resolver_cjs_1 = require("./profile_resolver.cjs");
function compareContributionOrder(a, b) {
    const order = (Number.isFinite(a.order) ? a.order : Number.MAX_SAFE_INTEGER) - (Number.isFinite(b.order) ? b.order : Number.MAX_SAFE_INTEGER);
    // Equal ranks must not inherit package discovery or saved-skill order.
    const first = String(a.id || ''), second = String(b.id || '');
    return order || (first < second ? -1 : first > second ? 1 : 0);
}
function createRegistry(profile, manifests, baseURL, packageBaseURLs = {}) {
    const registry = { tools: [], skills: [], previewSkills: [], panels: [], skins: [], categories: [] };
    const categories = new Set();
    for (const m of (0, profile_resolver_cjs_1.validateComposition)(profile, manifests)) {
        for (const kind of ['tools', 'skills', 'panels', 'skins'])
            for (const entry of m.contributes?.[kind] || []) {
                const row = { ...entry, packageId: m.id, packageVersion: m.version, packageManaged: m.files.includes(entry.url) };
                for (const key of ['url', 'embedUrl', 'frontpage', 'localDevUrl', 'devUrl']) {
                    if (row[key])
                        row[key] = new URL(row[key], packageBaseURLs[m.id] || baseURL).href;
                }
                if (row.category)
                    categories.add(row.category);
                // Preview skills share ID validation and package ownership with released skills.
                if (kind === 'skills' && row.preview === true)
                    registry.previewSkills.push(row);
                else
                    registry[kind].push(row);
            }
    }
    for (const kind of ['tools', 'skills', 'previewSkills', 'panels', 'skins'])
        registry[kind].sort(compareContributionOrder);
    registry.categories = [...categories];
    return registry;
}
