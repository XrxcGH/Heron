// Stops a release that is not newer than every one before it, because copies of Heron never go back.
//   node scripts/newer.mjs VERSION [TAG...]
import { pathToFileURL } from 'node:url';

/** Below zero when `a` comes before `b`, as copies of Heron compare them. */
export function compare(a, b) {
  const [first, second] = [a, b].map((version) => {
    const [numbers, ...early] = version.replace(/^v/, '').split('+')[0].split('-');
    return { numbers: numbers.split('.').map(Number), early: early.join('-') };
  });
  for (let i = 0; i < 3; i++) if (first.numbers[i] !== second.numbers[i]) return first.numbers[i] - second.numbers[i];
  // An early version, such as an alpha, comes before the finished one.
  if (!first.early || !second.early) return Number(!first.early) - Number(!second.early);
  const [parts, others] = [first.early.split('.'), second.early.split('.')];
  for (let i = 0; i < Math.min(parts.length, others.length); i++) {
    if (parts[i] === others[i]) continue;
    const [one, other] = [parts[i], others[i]].map((part) => (/^\d+$/.test(part) ? Number(part) : null));
    if (one !== null && other !== null) return one - other;
    // A number comes before a word.
    if (one !== null || other !== null) return one !== null ? -1 : 1;
    return parts[i] < others[i] ? -1 : 1;
  }
  return parts.length - others.length;
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? '').href) {
  const [version, ...tags] = process.argv.slice(2);
  const later = tags.filter((tag) => /^v\d+\.\d+\.\d+/.test(tag) && compare(version, tag) <= 0);
  if (later.length) throw new Error(`${version} is not newer than ${later.join(', ')}.`);
}
