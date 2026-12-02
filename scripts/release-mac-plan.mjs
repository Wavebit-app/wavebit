// For Release macOS: the newest public release, if it still lacks its Mac files.
import { execFileSync } from 'node:child_process';
import { appendFileSync } from 'node:fs';
import { macPending } from './release-platforms.mjs';

const gh = (...args) =>
  execFileSync('gh', args, {
    encoding: 'utf8',
    stdio: ['ignore', 'pipe', 'inherit'],
  }).trim();
const repository = process.env.GITHUB_REPOSITORY;
const output = (text) => appendFileSync(process.env.GITHUB_OUTPUT, text);

const latest = JSON.parse(gh('api', `repos/${repository}/releases/latest`));
if (!macPending(latest)) {
  console.log(`${latest.tag_name} has its Mac files; nothing to do`);
  output('tag=\n');
  process.exit(0);
}
const tag = latest.tag_name;
const version = /^v?(\d+\.\d+\.\d+)$/.exec(tag)?.[1];
if (!version) throw new Error(`Unexpected release tag ${tag}`);
const sha = JSON.parse(gh('api', `repos/${repository}/commits/${tag}`)).sha;
if (!/^[a-f0-9]{40}$/.test(sha)) throw new Error('Invalid tag commit');
output(`tag=${tag}\nversion=${version}\nsha=${sha}\n`);
console.log(`${tag} (${sha.slice(0, 7)}) still needs its Mac files`);
