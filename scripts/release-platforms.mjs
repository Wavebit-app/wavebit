// Which platforms a release may publish. Pure, so it can be tested.

export const PLATFORMS = ['win32-x64', 'linux-x64', 'darwin-arm64'];
/** A release never goes out without these. */
export const REQUIRED = ['win32-x64', 'linux-x64'];
/** Built by its own workflow when GitHub has no Mac for the release (release-mac.yml). */
export const LATER = 'darwin-arm64';

/**
 * A job called `name`, or `name` inside a called workflow ("ci / name").
 * A plain comparison: job names never become a regular expression.
 */
const named = (job, name) =>
  job.name === name || job.name.endsWith(` / ${name}`);

/**
 * A job GitHub never gave a machine: cancelled before any step ran ("The job
 * was not acquired by Runner of type hosted"). Any other cancellation or
 * failure means the build itself went wrong.
 */
export const neverStarted = (job) =>
  job.conclusion === 'cancelled' && (job.steps ?? []).length === 0;

/**
 * The platforms this release run may publish, from its jobs. Lint, typecheck
 * and tests, Windows and Linux must all have passed. Release doesn't build
 * macOS (release-mac.yml adds it right after); a run that did, as older ones
 * did, ships it when it built and goes without it when no Mac was free.
 */
export function shippable(jobs) {
  const one = (name) => {
    const found = jobs.filter((job) => named(job, name));
    if (found.length !== 1)
      throw new Error(`Expected one "${name}" job, found ${found.length}`);
    return found[0];
  };
  if (one('Lint, typecheck and tests').conclusion !== 'success')
    throw new Error('Lint, typecheck and tests did not pass');
  for (const platform of REQUIRED)
    if (one(`Package (${platform})`).conclusion !== 'success')
      throw new Error(`${platform} did not build`);
  const macs = jobs.filter((job) => named(job, `Package (${LATER})`));
  if (macs.length === 0) return [...REQUIRED];
  const mac = one(`Package (${LATER})`);
  if (mac.conclusion === 'success') return [...PLATFORMS];
  if (neverStarted(mac)) return [...REQUIRED];
  throw new Error(`${LATER} did not build (${mac.conclusion})`);
}

/** RELEASE_PLATFORMS as the publisher reads it: all three unless the gate said otherwise. */
export function parsePlatforms(value) {
  if (!value) return [...PLATFORMS];
  const list = value.split(',').map((p) => p.trim());
  if (list.some((p) => !PLATFORMS.includes(p)))
    throw new Error(`Unknown platform in ${value}`);
  if (REQUIRED.some((p) => !list.includes(p)))
    throw new Error(`A release needs ${REQUIRED.join(' and ')}`);
  return PLATFORMS.filter((p) => list.includes(p));
}

/** The newest release still waits for its Mac files. */
export const macPending = (release) =>
  !!release &&
  !release.draft &&
  !release.prerelease &&
  !(release.assets ?? []).some((asset) => asset.name === 'latest-mac.yml');

/** Which of the Mac build's files a public release doesn't have yet. */
export const missingAssets = (local, remote) =>
  local.filter((name) => !remote.includes(name));
