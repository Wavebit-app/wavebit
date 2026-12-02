// Checks the downloaded build files against each platform's SHA256SUMS before
// anything reaches GitHub. Returns every file name that checked out.
import { createHash } from 'node:crypto';
import { readdirSync, readFileSync } from 'node:fs';
import path from 'node:path';

export function verifiedAssets(dir, targets) {
  const entries = readdirSync(dir, { withFileTypes: true });
  const invalid = entries
    .filter(
      (entry) => !entry.isFile() || !/^[a-zA-Z0-9._+-]+$/.test(entry.name),
    )
    .map((entry) => entry.name);
  if (invalid.length > 0)
    throw new Error(`Unexpected release asset entries: ${invalid.join(', ')}`);
  const names = entries.map((entry) => entry.name).sort();
  const verified = new Set();
  for (const target of targets) {
    const checksum = names.find((name) =>
      name.startsWith(`SHA256SUMS-${target}-`),
    );
    if (!checksum) throw new Error(`Missing checksums for ${target}`);
    for (const line of readFileSync(path.join(dir, checksum), 'utf8')
      .trim()
      .split('\n')) {
      const match = /^([a-f0-9]{64})  ([a-zA-Z0-9._+-]+)$/.exec(line);
      if (!match || !names.includes(match[2]))
        throw new Error('Invalid checksum manifest');
      const digest = createHash('sha256')
        .update(readFileSync(path.join(dir, match[2])))
        .digest('hex');
      if (digest !== match[1])
        throw new Error(`Checksum mismatch: ${match[2]}`);
      verified.add(match[2]);
    }
    verified.add(checksum);
  }
  if (names.some((name) => !verified.has(name)))
    throw new Error('Unverified release asset');
  return names;
}
