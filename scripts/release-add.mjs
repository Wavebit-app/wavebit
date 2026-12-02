// For Release macOS: adds the verified Mac files to the public release they
// were built for. Only files the release doesn't have are uploaded; one that
// exists must match byte for byte. Nothing is ever replaced.
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { readFileSync } from 'node:fs';
import path from 'node:path';
import { LATER, missingAssets } from './release-platforms.mjs';
import { verifiedAssets } from './release-verify.mjs';

const gh = (...args) =>
  execFileSync('gh', args, {
    encoding: 'utf8',
    stdio: ['ignore', 'pipe', 'inherit'],
  }).trim();
const repository = process.env.GITHUB_REPOSITORY;
const tag = process.env.RELEASE_TAG;
const sha = process.env.RELEASE_SHA;
if (!/^v?\d+\.\d+\.\d+$/.test(tag ?? '') || !/^[a-f0-9]{40}$/.test(sha ?? ''))
  throw new Error('Invalid release context');

const names = verifiedAssets('release-assets', [LATER]);
const release = JSON.parse(
  gh('api', `repos/${repository}/releases/tags/${tag}`),
);
if (release.draft) throw new Error(`${tag} is still a draft`);
const tagged = JSON.parse(gh('api', `repos/${repository}/commits/${tag}`)).sha;
if (tagged !== sha)
  throw new Error('The Mac build is not of the tagged commit');

const remote = JSON.parse(
  gh(
    'api',
    '--paginate',
    '--slurp',
    `repos/${repository}/releases/${release.id}/assets?per_page=100`,
  ),
).flat();
const digest = (buffer) => createHash('sha256').update(buffer).digest('hex');
for (const asset of remote.filter((a) => names.includes(a.name))) {
  const bytes = execFileSync(
    'gh',
    [
      'api',
      '-H',
      'Accept: application/octet-stream',
      `repos/${repository}/releases/assets/${asset.id}`,
    ],
    { maxBuffer: 1024 * 1024 * 1024 },
  );
  if (
    digest(bytes) !==
    digest(readFileSync(path.join('release-assets', asset.name)))
  )
    throw new Error(`${tag} already has a different ${asset.name}`);
}
const upload = missingAssets(
  names,
  remote.map((a) => a.name),
);
// The update manifest goes last, so no Mac asks for files not there yet.
upload.sort((a, b) => (a === 'latest-mac.yml') - (b === 'latest-mac.yml'));
for (const name of upload)
  gh(
    'release',
    'upload',
    tag,
    path.join('release-assets', name),
    '--repo',
    repository,
  );
console.log(
  upload.length
    ? `Added ${upload.length} Mac files to ${tag}`
    : `${tag} already had its Mac files`,
);
