// Before publishing: which platforms this release run built (release-platforms.mjs).
// Fails the publish job unless lint, tests, Windows and Linux all passed.
import { execFileSync } from 'node:child_process';
import { appendFileSync } from 'node:fs';
import { LATER, shippable } from './release-platforms.mjs';

const repository = process.env.GITHUB_REPOSITORY;
const run = process.env.GITHUB_RUN_ID;
const attempt = process.env.GITHUB_RUN_ATTEMPT;
if (!/^\d+$/.test(run ?? '') || !/^\d+$/.test(attempt ?? ''))
  throw new Error('Invalid run context');
const pages = JSON.parse(
  execFileSync(
    'gh',
    [
      'api',
      '--paginate',
      '--slurp',
      `repos/${repository}/actions/runs/${run}/attempts/${attempt}/jobs?per_page=100`,
    ],
    { encoding: 'utf8', stdio: ['ignore', 'pipe', 'inherit'] },
  ),
);
const jobs = pages.flatMap((page) => page.jobs);
const platforms = shippable(jobs);
if (!platforms.includes(LATER))
  console.log(
    `::notice::No macOS machine was free, so this release goes out for Windows and Linux now; Release macOS adds ${LATER} when one is.`,
  );
appendFileSync(process.env.GITHUB_OUTPUT, `platforms=${platforms.join(',')}\n`);
console.log(`Publishing ${platforms.join(', ')}`);
