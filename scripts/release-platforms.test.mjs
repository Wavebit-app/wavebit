import assert from 'node:assert/strict';
import test from 'node:test';
import {
  macPending,
  missingAssets,
  neverStarted,
  parsePlatforms,
  shippable,
} from './release-platforms.mjs';

const job = (name, conclusion, steps = [{ name: 'Set up job' }]) => ({
  name: `ci / ${name}`,
  conclusion,
  steps,
});

const run = (mac) => [
  { name: 'version', conclusion: 'success', steps: [{}] },
  job('Lint, typecheck and tests', 'success'),
  job('Package (win32-x64)', 'success'),
  job('Package (linux-x64)', 'success'),
  mac,
];

test('every platform built: all three ship', () => {
  assert.deepEqual(shippable(run(job('Package (darwin-arm64)', 'success'))), [
    'win32-x64',
    'linux-x64',
    'darwin-arm64',
  ]);
});

test('Release builds Windows and Linux only: they ship, and the Mac follows', () => {
  assert.deepEqual(shippable(run(null).filter(Boolean)), [
    'win32-x64',
    'linux-x64',
  ]);
  assert.throws(
    () =>
      shippable([
        ...run(job('Package (darwin-arm64)', 'success')),
        job('Package (darwin-arm64)', 'success'),
      ]),
    /Expected one "Package \(darwin-arm64\)" job, found 2/,
  );
});

test('no Mac was free: Windows and Linux ship now', () => {
  const mac = job('Package (darwin-arm64)', 'cancelled', []);
  assert.equal(neverStarted(mac), true);
  assert.deepEqual(shippable(run(mac)), ['win32-x64', 'linux-x64']);
});

test('a Mac build that started and failed, or was cancelled mid-way, stops the release', () => {
  assert.throws(
    () => shippable(run(job('Package (darwin-arm64)', 'failure'))),
    /darwin-arm64 did not build/,
  );
  assert.throws(
    () => shippable(run(job('Package (darwin-arm64)', 'cancelled'))),
    /darwin-arm64 did not build/,
  );
});

test('failed tests, Windows or Linux always stop the release', () => {
  const mac = job('Package (darwin-arm64)', 'success');
  for (const broken of [
    'Lint, typecheck and tests',
    'Package (win32-x64)',
    'Package (linux-x64)',
  ]) {
    const jobs = run(mac).map((j) =>
      j.name === `ci / ${broken}`
        ? { ...j, conclusion: 'cancelled', steps: [] }
        : j,
    );
    assert.throws(() => shippable(jobs), /did not/);
  }
  assert.throws(
    () => shippable(run(mac).filter((j) => !/linux/.test(j.name))),
    /Expected one "Package \(linux-x64\)" job, found 0/,
  );
});

test('the publisher reads its platforms, and never fewer than Windows and Linux', () => {
  assert.deepEqual(parsePlatforms(''), [
    'win32-x64',
    'linux-x64',
    'darwin-arm64',
  ]);
  assert.deepEqual(parsePlatforms('linux-x64,win32-x64'), [
    'win32-x64',
    'linux-x64',
  ]);
  assert.throws(
    () => parsePlatforms('darwin-arm64'),
    /needs win32-x64 and linux-x64/,
  );
  assert.throws(
    () => parsePlatforms('win32-x64,linux-x64,beos'),
    /Unknown platform/,
  );
});

test('a public release without latest-mac.yml waits for its Mac files', () => {
  const assets = (...names) => names.map((name) => ({ name }));
  assert.equal(
    macPending({ assets: assets('latest.yml', 'latest-linux.yml') }),
    true,
  );
  assert.equal(macPending({ assets: assets('latest-mac.yml') }), false);
  assert.equal(macPending({ draft: true, assets: [] }), false);
  assert.equal(macPending({ prerelease: true, assets: [] }), false);
  assert.equal(macPending(null), false);
});

test('only files the release lacks are uploaded', () => {
  assert.deepEqual(
    missingAssets(['a.zip', 'latest-mac.yml'], ['a.zip', 'latest.yml']),
    ['latest-mac.yml'],
  );
});

test('job names are matched as text, not as patterns', () => {
  const mac = job('Package (darwin-arm64)', 'success');
  // A look-alike name must not stand in for the real job.
  const lookalike = run(mac).map((j) =>
    /linux/.test(j.name) ? { ...j, name: 'ci / Package (linux.x64)' } : j,
  );
  assert.throws(() => shippable(lookalike), /found 0/);
  // Called directly, without the "ci / " prefix, it still counts.
  const plain = run(mac).map((j) => ({
    ...j,
    name: j.name.replace(/^ci \/ /, ''),
  }));
  assert.equal(shippable(plain).length, 3);
});
