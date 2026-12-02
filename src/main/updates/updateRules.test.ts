import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
  errorKind,
  isMissingManifest,
  isNewer,
  isUnsignedMacError,
  nextLaunchState,
} from './updateRules.ts';

test('compares versions as numbers', () => {
  assert.equal(isNewer('1.10.0', '1.9.9'), true);
  assert.equal(isNewer('1.0.0', '1.0.0'), false);
  assert.equal(isNewer('1.0.0', '1.0.1'), false);
  assert.equal(isNewer('2.0', '1.9.9'), true);
});

test('a first install announces nothing', () => {
  assert.deepEqual(nextLaunchState(null, '1.0.0'), {
    lastVersion: '1.0.0',
    unseen: false,
  });
});

test('moving to a newer version announces it', () => {
  assert.deepEqual(
    nextLaunchState({ lastVersion: '1.0.0', unseen: false }, '1.1.0'),
    { lastVersion: '1.1.0', unseen: true },
  );
});

test('an unpressed label survives relaunches, a pressed one stays gone', () => {
  assert.equal(
    nextLaunchState({ lastVersion: '1.1.0', unseen: true }, '1.1.0').unseen,
    true,
  );
  assert.equal(
    nextLaunchState({ lastVersion: '1.1.0', unseen: false }, '1.1.0').unseen,
    false,
  );
});

test('going back a version announces nothing', () => {
  assert.equal(
    nextLaunchState({ lastVersion: '1.1.0', unseen: false }, '1.0.0').unseen,
    false,
  );
});

test('tells an unsigned macOS refusal from other errors', () => {
  assert.equal(
    isUnsignedMacError('Could not get code signature for running application'),
    true,
  );
  assert.equal(isUnsignedMacError('net::ERR_FAILED'), false);
});

test('names network failures', () => {
  assert.equal(errorKind('net::ERR_INTERNET_DISCONNECTED'), 'network');
  assert.equal(errorKind('HttpError: 404'), 'failed');
});

test('a release whose files for this platform are still coming is not an error', () => {
  assert.equal(
    isMissingManifest(
      'Cannot find latest-mac.yml in the latest release artifacts (https://github.com/Wavebit-app/wavebit/releases/download/v1.11.0/latest-mac.yml): HttpError: 404',
    ),
    true,
  );
  assert.equal(isMissingManifest('HttpError: 404 latest-linux.yml'), true);
  assert.equal(isMissingManifest('net::ERR_INTERNET_DISCONNECTED'), false);
  assert.equal(isMissingManifest('HttpError: 404 Not Found'), false);
});
