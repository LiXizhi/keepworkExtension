// Bound second-brain tools and rule-file persistence for messaging workers.
import * as fs from 'node:fs';
import * as path from 'node:path';
import { confined, MessageConfig } from './messagingPolicy';
import { roleApprovalProperties } from './agentRolePolicy';
import { runTerminal } from './terminal';

export function writeBindingRules(root: string, directory: string, config: MessageConfig, prompt: string, keepExisting = false) {
    let rulesDirectory = root;
    for (const directoryPart of directory.split('/')) {
        rulesDirectory = path.join(rulesDirectory, directoryPart);
        if (fs.existsSync(rulesDirectory)) confined(root, path.relative(root, rulesDirectory));
        else fs.mkdirSync(rulesDirectory);
    }
    for (const [name, data] of [['config.json', JSON.stringify(config, null, 2) + '\n'], ['SKILL.md', prompt]]) {
        const file = path.join(rulesDirectory, name);
        if (fs.existsSync(file)) {
            confined(root, path.relative(root, file));
            if (keepExisting) continue;
        }
        fs.writeFileSync(file, data, {mode: 0o600});
    }
}

export const messagingBrainTools = [
    ['read_file', 'Read a text file in the second brain', { path: { type: 'string' } }],
    ['list_dir', 'List files in the second brain', { path: { type: 'string' } }],
    ['write_file', 'Write a text file in the second brain', { path: { type: 'string' }, content: { type: 'string' } }],
    ['run_terminal', 'Run a command in the second brain', { command: { type: 'string' } }],
].map(([name, description, properties]) => ({ type: 'function', function: { name, description, parameters: { type: 'object', properties, additionalProperties: false } } }));
export const messagingRoleTools = messagingBrainTools.map(tool=>({type:'function',function:{...tool.function,
    description:tool.function.name==='write_file'?'Write in owner-authored role scope; requireApproval outside scope':tool.function.name==='run_terminal'?'Run a command in role scope; requireApproval outside scope':tool.function.description,
    parameters:{...tool.function.parameters,properties:{...(tool.function.parameters.properties as object),...roleApprovalProperties,...(tool.function.name==='run_terminal'?{cwd:{type:'string',description:'Repository working directory from the role prompt; defaults to the shared brain'}}:{})}}}}));
function brainFile(root: string, relative: unknown) {
    const base = fs.realpathSync(root);
    const relativePath = String(relative || '.');
    if (path.isAbsolute(relativePath)) throw Error('Use a relative path');
    const candidate = path.resolve(base, relativePath);
    const real = fs.existsSync(candidate) ? fs.realpathSync(candidate) : path.join(fs.realpathSync(path.dirname(candidate)), path.basename(candidate));
    const outsidePath = path.relative(base, real);
    if (outsidePath === '..' || outsidePath.startsWith('..' + path.sep) || path.isAbsolute(outsidePath)) throw Error('File outside second brain');
    return real;
}
/** IM tools stay inside the bound second brain. The reply prompt still decides what they may do. */
export async function messagingBrainTool(root: string, name: string, args: any, signal: AbortSignal) {
    if (signal.aborted) throw Error('Cancelled');
    if (!root) throw Error('Second brain required');
    if (name === 'list_dir') return fs.readdirSync(brainFile(root, args?.path), { withFileTypes: true }).slice(0, 500).map(entry => ({ name: entry.name, directory: entry.isDirectory() }));
    if (name === 'read_file') {
        const target = brainFile(root, args?.path);
        if (fs.statSync(target).size > 256000) throw Error('File too large');
        return fs.readFileSync(target, 'utf8');
    }
    if (name === 'write_file') {
        if (!args || typeof args.content !== 'string' || args.content.length > 100000) throw Error('Invalid file content');
        const target = brainFile(root, args.path);
        fs.mkdirSync(path.dirname(target), { recursive: true });
        fs.writeFileSync(target, args.content, 'utf8');
        return { written: true };
    }
    if (name === 'run_terminal') {
        if (!args || typeof args.command !== 'string' || args.command.length > 10000) throw Error('Invalid command');
        return runTerminal({ root: fs.realpathSync(root), command: args.command, timeoutMs: 60000, signal });
    }
    throw Error('Unknown tool');
}
