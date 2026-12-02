import assert from 'node:assert/strict';
import { createHash, randomUUID } from 'node:crypto';
import { spawnSync } from 'node:child_process';
import {
  chmodSync,
  existsSync,
  mkdirSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from 'node:fs';
import path from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';

const script = fileURLToPath(new URL('./release-add.mjs', import.meta.url));

test('refuses changed Mac files before asking GitHub anything', () => {
  if (process.platform !== 'linux') return;
  const root = path.resolve(`.release-add-test-${randomUUID()}`);
  const assets = path.join(root, 'release-assets');
  const bin = path.join(root, 'bin');
  const calls = path.join(root, 'github-calls.txt');
  mkdirSync(assets, { recursive: true });
  mkdirSync(bin, { recursive: true });
  try {
    const files = {
      'wavebit-1.2.3-mac.zip': 'mac bytes',
      'latest-mac.yml': 'version: 1.2.3',
    };
    for (const [name, contents] of Object.entries(files))
      writeFileSync(path.join(assets, name), contents);
    const lines = Object.keys(files).map(
      (name) =>
        `${createHash('sha256')
          .update(readFileSync(path.join(assets, name)))
          .digest('hex')}  ${name}`,
    );
    writeFileSync(
      path.join(assets, 'SHA256SUMS-darwin-arm64-1.2.3.txt'),
      `${lines.join('\n')}\n`,
    );
    writeFileSync(path.join(assets, 'wavebit-1.2.3-mac.zip'), 'tampered');

    const gh = path.join(bin, 'gh');
    writeFileSync(
      gh,
      `#!/bin/sh\nprintf '%s\\n' "$*" >> "$GITHUB_CALL_LOG"\nexit 1\n`,
    );
    chmodSync(gh, 0o755);
    const result = spawnSync(process.execPath, [script], {
      cwd: root,
      encoding: 'utf8',
      env: {
        ...process.env,
        GITHUB_REPOSITORY: 'Wavebit-app/wavebit',
        RELEASE_TAG: 'v1.2.3',
        RELEASE_SHA: 'a'.repeat(40),
        GITHUB_CALL_LOG: calls,
        PATH: `${bin}:${process.env.PATH}`,
      },
    });
    assert.notEqual(result.status, 0);
    assert.match(result.stderr, /Checksum mismatch: wavebit-1\.2\.3-mac\.zip/);
    assert.equal(existsSync(calls), false, 'GitHub must not be called');
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});
